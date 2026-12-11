//! The Brain's side of a call between members (ADR 0037): it runs the
//! call's rules (`call::machine`) and carries out what they ask. The rules
//! decide; this file reads the buttons, the mute and the wake word, and
//! makes the sounds, the media and the network calls they ask for.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pinna_audio::{Pcm, Speaker, tone};
use pinna_hal::anim::Effect as Led;
use ring::rand::{SecureRandom, SystemRandom};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::{Brain, Phase};
use crate::call::machine::{self, AnsweredBy, CallId, Effect, EndReason, Member, Refusal};
use crate::call::media::Media;
use crate::call::{Event, Rung, Serving, phrases};
use crate::settings::Mode;
use crate::timeline::EventKind;

/// Pause between two plays of a ring or ringback clip (ADR 0037).
const RING_PAUSE: Duration = Duration::from_secs(2);
/// The longest the first ring waits for its sentence to be said (ADR 0037).
const SAID_WAIT: Duration = Duration::from_secs(4);

/// A `start_call` waiting for each member it rang to answer (ADR 0037).
pub(super) struct Dialing {
    pub(super) id: CallId,
    to: Vec<Member>,
    rung: Rung,
    reply: oneshot::Sender<Result<Rung, Refusal>>,
}

impl Brain {
    /// Whether the satellite group takes calls here: standalone mode, with
    /// the group on (ADR 0037).
    fn call_group_on(&self) -> bool {
        self.mode() == Mode::Standalone && self.local.group_on()
    }

    /// Whether `mac` is still a member of this satellite's group. Without the
    /// group built there is nothing to check against, and the call stays.
    fn call_member(&self, mac: &str) -> bool {
        self.shared.calls.group().is_none_or(|g| {
            g.other_members()
                .iter()
                .any(|(m, _)| m.mac.eq_ignore_ascii_case(mac))
        })
    }

    /// Something a ring must not interrupt: a request, an alarm, calibration,
    /// a recording, a confirmation, enrollment, or the baby monitor (ADR
    /// 0037). The call's own state is checked by the machine.
    fn call_busy_here(&self) -> bool {
        self.phase != Phase::Idle
            || self.local.run.is_some()
            || self.pending.is_some()
            || self.call_busy_beside_request()
    }

    /// The busy list without the request: what keeps `start_call`, which runs
    /// inside a request, from calling (ADR 0037).
    fn call_busy_beside_request(&self) -> bool {
        self.ringing.is_some()
            || self.calibration.is_some()
            || self.recording.is_some()
            || self.presence.is_some()
            || self.enrolling()
            || self.baby_monitor_busy()
            || self.dots_busy()
    }

    /// One event of a call: the peers' messages, the `start_call` tool and
    /// the machine's own timers.
    pub(super) fn call_event(&mut self, event: Event) {
        let now = Instant::now();
        match event {
            Event::Dial {
                to,
                everyone,
                reply,
            } => {
                let refused = if self.mode() != Mode::Standalone {
                    Some(Refusal::Mode)
                } else if !self.local.group_on() {
                    Some(Refusal::Unavailable)
                } else if self.muted() {
                    Some(Refusal::Muted)
                } else if self.call_busy_beside_request() {
                    Some(Refusal::Busy)
                } else {
                    None
                };
                if let Some(why) = refused {
                    let _ = reply.send(Err(why));
                    return;
                }
                let Some(id) = new_call_id() else {
                    let _ = reply.send(Err(Refusal::Unavailable));
                    return;
                };
                self.call_refusal = None;
                match self.call.dial(now, id, to.clone(), everyone) {
                    Err(why) => {
                        let _ = reply.send(Err(why));
                    }
                    Ok(effects) => {
                        self.dialing = Some(Dialing {
                            id,
                            to,
                            rung: Vec::new(),
                            reply,
                        });
                        self.run_call(effects);
                    }
                }
            }
            Event::Ring {
                from,
                id,
                everyone,
                reply,
            } => {
                let answer = self.ring_in(now, from, id, everyone);
                let _ = reply.send(answer);
            }
            Event::PickUp { mac, id, reply } => {
                let (connected, effects) = self.call.pick_up(now, &mac, id);
                let _ = reply.send(connected);
                self.run_call(effects);
            }
            Event::HangUp { mac, id, reason } => {
                let effects = self.call.remote_hang_up(now, &mac, id, reason);
                self.run_call(effects);
            }
            Event::RingResult { mac, id, result } => {
                if let Err(why) = result {
                    self.call_refusal = Some(why);
                }
                let effects = self.call.ring_result(now, &mac, id, result);
                self.run_call(effects);
                self.ring_answered(&mac, id, result);
            }
            Event::PickUpResult { id, connected } => {
                let effects = self.call.pick_up_result(now, id, connected);
                self.run_call(effects);
            }
            Event::Media { id, note } => {
                if self.call.connected().is_some_and(|(call, _)| call == id) {
                    let effects = match note {
                        crate::call::MediaNote::SpeechHere => self.call.speech_here(now),
                        crate::call::MediaNote::SpeechThere => self.call.speech_there(now),
                        crate::call::MediaNote::AudioThere => self.call.audio_there(now),
                    };
                    self.run_call(effects);
                }
            }
        }
    }

    /// A member rings this satellite: refused, or the call rings (ADR 0037).
    fn ring_in(
        &mut self,
        now: Instant,
        from: Member,
        id: CallId,
        everyone: bool,
    ) -> Result<(), Refusal> {
        // In the record's order: PeerService checked the password first.
        let refused = if self.mode() != Mode::Standalone {
            Some(Refusal::Mode)
        } else if !self.local.group_on() {
            Some(Refusal::Unavailable)
        } else if !self.settings.calls() {
            Some(Refusal::CallsOff)
        } else if self.muted() {
            Some(Refusal::Muted)
        } else if (!self.call.is_busy() && self.call_busy_here()) || self.dots_busy() {
            // A ChatGPT Dots call holds the microphone and the live lane (ADR 0050).
            // A ring for the call this satellite already rings is no new busy
            // state: the machine answers it.
            Some(Refusal::Busy)
        } else {
            None
        };
        if let Some(why) = refused {
            return Err(why);
        }
        let effects = self.call.incoming(now, from, id, everyone)?;
        self.run_call(effects);
        Ok(())
    }

    /// Keeps a `start_call` waiting for each member rung: once every one has
    /// answered, the tool gets the list.
    fn ring_answered(&mut self, mac: &str, id: CallId, result: Result<(), Refusal>) {
        let Some(dialing) = self.dialing.as_mut().filter(|d| d.id == id) else {
            return;
        };
        // Counted here, where every member's refusal arrives, also those its
        // PeerService gave before its Brain was asked.
        if let Err(why) = result {
            self.shared.counters.calls.refused(refusal_name(why));
        }
        if let Some(member) = dialing.to.iter().find(|m| m.mac == mac).cloned()
            && !dialing.rung.iter().any(|(m, _)| m.mac == mac)
        {
            dialing.rung.push((member, result));
        }
        if dialing.rung.len() == dialing.to.len()
            && let Some(done) = self.dialing.take()
        {
            let _ = done.reply.send(Ok(done.rung));
        }
    }

    /// Runs what the machine asked, in order, then keeps the view in step.
    fn run_call(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Ring { to, id, everyone } => {
                    let calls = self.shared.calls.clone();
                    let tx = self.self_tx.clone();
                    tokio::spawn(async move {
                        let result = calls.ring(&to, id, everyone).await;
                        let mac = to.mac.clone();
                        let _ = tx
                            .send(crate::voice::Input::Call(Event::RingResult {
                                mac,
                                id,
                                result,
                            }))
                            .await;
                    });
                }
                Effect::PickUp { to, id } => {
                    let calls = self.shared.calls.clone();
                    let tx = self.self_tx.clone();
                    tokio::spawn(async move {
                        let connected = calls.pick_up(&to, id).await;
                        let _ = tx
                            .send(crate::voice::Input::Call(Event::PickUpResult {
                                id,
                                connected,
                            }))
                            .await;
                    });
                }
                Effect::HangUp { to, id, reason } => {
                    let calls = self.shared.calls.clone();
                    tokio::spawn(async move { calls.hang_up(&to, id, reason).await });
                }
                Effect::RingTone(on) => {
                    let first = self.call_said_wait.take();
                    let running = self.call_ring.take();
                    self.call_ring = self.call_loop(on, running, tone::call_ring, first);
                }
                Effect::Ringback(on) => {
                    let running = self.call_ringback.take();
                    self.call_ringback = self.call_loop(on, running, tone::call_ringback, None);
                }
                Effect::ConnectTone => self.play_call_clip(tone::call_connected()),
                Effect::EndTone => self.play_call_clip(tone::call_ended()),
                Effect::Say(phrase) => self.say_call(phrase),
                Effect::StartMedia { peer, id } => {
                    self.shared.counters.calls.outcome("answered");
                    // Drops counted for an earlier call's stream don't count here.
                    let _ = self.shared.calls.take_dropped();
                    self.shared.calls.serve(Some(Serving {
                        id,
                        mac: peer.mac.clone(),
                        mic_open: false,
                    }));
                    let live = self.speaker.as_ref().map(|s| s.live());
                    if let Some(live) = &live {
                        live.set_gain(self.live_gain());
                    }
                    self.call_live.clone_from(&live);
                    self.call_media = Some(Media::start(
                        self.shared.calls.clone(),
                        peer,
                        id,
                        live,
                        self.self_tx.clone(),
                    ));
                }
                Effect::MicOpen(on) => {
                    if let Some((id, peer)) =
                        self.call.connected().map(|(id, p)| (id, p.mac.clone()))
                    {
                        self.shared.calls.serve(Some(Serving {
                            id,
                            mac: peer,
                            mic_open: on,
                        }));
                    }
                }
                Effect::StopMedia => {
                    self.shared.calls.serve(None);
                    self.call_media = None;
                    if let Some(live) = self.call_live.take() {
                        live.set_gain(1.0);
                    }
                }
                Effect::Missed { from } => {
                    tracing::info!("missed a call from {}", from.name);
                    crate::timeline::event(EventKind::Call, &format!("missed from {}", from.name));
                }
                Effect::Ended { reason } => self.call_ended(reason),
                Effect::Changed => {
                    self.shared.calls.set_busy(self.call.is_busy());
                    self.refresh();
                }
            }
        }
        let view = self.call.view();
        self.call_since = view.as_ref().map(|v| v.since);
        if view.is_some() {
            self.call_end = None;
            self.call_last = view;
        }
    }

    /// One call's end: a log line with why and how long, the metrics and the
    /// timeline (ADR 0037). Runs before the view changes.
    fn call_ended(&mut self, reason: EndReason) {
        let secs = self
            .call_since
            .map_or(0, |since| Instant::now().duration_since(since).as_secs());
        let (sent, received) = self.shared.calls.take_dropped();
        tracing::info!(
            "call ended: {reason:?}, after {secs} s; chunks dropped: {sent} sending, {received} receiving"
        );
        crate::timeline::event(EventKind::Call, &format!("ended: {reason:?}"));
        self.shared.counters.calls.ended(end_name(reason), secs);
        // The status keeps it a while, so the dashboard can say why. A restart
        // takes the status with it.
        let last = self.call_last.take();
        let refusal = self.call_refusal.take();
        if reason != EndReason::Restarting
            && let Some(view) = last
        {
            self.call_end = Some(crate::call::Ended {
                refusal: refusal.filter(|_| reason == EndReason::Refused && !view.everyone),
                peer: view.peer,
                everyone: view.everyone,
                reason,
                at: Instant::now(),
            });
        }
    }

    /// Plays a call's clip on the voice lane, beside whatever plays, through
    /// its own task: the phase doesn't change (ADR 0037).
    fn play_call_clip(&self, clip: Pcm) {
        let Some(speaker) = self.speaker.clone() else {
            return;
        };
        tokio::spawn(async move {
            if let Err(e) = speaker.play_pcm(clip).await {
                tracing::warn!("call: the clip didn't play: {e}");
            }
        });
    }

    /// Starts or stops one clip repeated with a pause. `first` waits for the
    /// sentence before the first clip (ADR 0037).
    fn call_loop(
        &self,
        on: bool,
        running: Option<JoinHandle<()>>,
        clip: fn() -> Pcm,
        first: Option<oneshot::Receiver<()>>,
    ) -> Option<JoinHandle<()>> {
        if let Some(task) = running {
            task.abort();
        }
        let speaker = self.speaker.clone().filter(|_| on)?;
        Some(tokio::spawn(async move {
            speaker_loop(speaker, clip, first).await;
        }))
    }

    /// Says a sentence of the call through the group-message queue, which
    /// lets a call's own sentence play during the call (ADR 0037).
    fn say_call(&mut self, phrase: machine::Phrase) {
        let language = self.local.live().language.clone();
        let text = match phrase {
            machine::Phrase::CallFrom {
                caller,
                wake_word_answers,
            } => {
                let wake_word = wake_word_answers
                    .then(|| {
                        self.active_wake
                            .first()
                            .map(|id| self.opts.wake_words.phrase(id).to_owned())
                    })
                    .flatten();
                let text = phrases::say(
                    language.as_deref(),
                    &phrases::Phrase::CallFrom { caller, wake_word },
                );
                // The ring waits for this sentence before its first clip.
                let (tx, rx) = oneshot::channel();
                if let Some(id) = self.take_phrase(text, Instant::now()) {
                    self.call_said = Some((id, tx));
                    self.call_said_wait = Some(rx);
                }
                return;
            }
            machine::Phrase::NoAnswer { name } => {
                phrases::say(language.as_deref(), &phrases::Phrase::NoAnswer { name })
            }
            machine::Phrase::Dropped { name } => {
                phrases::say(language.as_deref(), &phrases::Phrase::Dropped { name })
            }
        };
        self.take_phrase(text, Instant::now());
    }

    /// The call's sentence was said: the ring's first clip may play.
    pub(super) fn call_said_done(&mut self, message: u64) {
        if self
            .call_said
            .as_ref()
            .is_some_and(|(id, _)| *id == message)
            && let Some((_, tx)) = self.call_said.take()
        {
            let _ = tx.send(());
        }
    }

    /// The volume of the live lane for a call: the reply volume over the
    /// master, as the voice lane gets (`apply_reply_volume`).
    pub(super) fn live_gain(&self) -> f32 {
        let Some(s) = &self.speaker else { return 0.0 };
        let master = s.volume_gain(self.settings.volume);
        let reply = s.volume_gain(self.settings.reply_volume());
        if master > 0.0 { reply / master } else { 0.0 }
    }

    /// Whether the call's microphone is open to the other side.
    fn call_mic_open(&self) -> bool {
        self.shared
            .calls
            .serving()
            .borrow()
            .as_ref()
            .is_some_and(|s| s.mic_open)
    }

    /// The call's ring on the Brain's LEDs: none without a call (ADR 0037).
    pub(super) fn call_led(&self) -> Option<Led> {
        let view = self.call.view()?;
        Some(match view.phase {
            machine::Phase::Ringing => Led::CallRinging,
            machine::Phase::Calling => Led::Calling,
            machine::Phase::Connected if self.call_mic_open() => Led::InCall,
            machine::Phase::Connected => Led::Calling,
        })
    }

    /// Acts on the call for the Action button, when one is up: answers a
    /// ring, or hangs up a call (ADR 0037, ADR 0048). The press after it
    /// does nothing, as the press's hold doesn't.
    pub(super) fn call_press(&mut self, now: Instant) -> bool {
        let Some(view) = self.call.view() else {
            return false;
        };
        let effects = match view.phase {
            machine::Phase::Ringing => self.call.answer(now, AnsweredBy::Action),
            machine::Phase::Calling | machine::Phase::Connected => {
                self.call.hang_up(now, EndReason::HungUp)
            }
        };
        self.call_pressed = Some(now);
        self.run_call(effects);
        true
    }

    /// The second press after a press that acted on a call: no gesture.
    pub(super) fn call_second_press(&mut self, now: Instant) -> bool {
        self.call_pressed
            .take()
            .is_some_and(|t| now.duration_since(t) < super::DOUBLE_PRESS)
    }

    /// The wake word during a call: it answers a ring to this satellite
    /// alone, and does nothing else (ADR 0037).
    pub(super) fn call_wake(&mut self, id: &str, level: f32, score: f32) {
        let view = self.call.view();
        let alone = view
            .as_ref()
            .is_some_and(|v| v.phase == machine::Phase::Ringing && !v.everyone);
        if alone {
            // A claim with the busy bonus keeps a member next door from
            // answering the word as a request.
            self.send_claim(id, level, score, true);
            let effects = self.call.answer(Instant::now(), AnsweredBy::WakeWord);
            self.run_call(effects);
        } else {
            tracing::info!("wake word during a call: no request starts");
        }
    }

    /// Once a second, and after every change: ends a call whose group or mode
    /// no longer allows it, or whose member has left the group.
    pub(super) fn call_checks(&mut self, now: Instant) {
        if !self.call.is_busy() {
            return;
        }
        let left = !self.call_group_on()
            || self
                .call
                .view()
                .and_then(|v| v.peer)
                .is_some_and(|peer| !self.call_member(&peer.mac));
        // The wire's reason for a satellite whose settings refuse calls now
        // (ADR 0037).
        if left {
            let effects = self.call.hang_up(now, EndReason::CallsOff);
            self.run_call(effects);
        }
    }

    /// The machine's next limit, for the run loop's timer.
    pub(super) fn call_tick(&mut self, now: Instant) {
        let effects = self.call.tick(now);
        self.run_call(effects);
    }

    /// Ends the call for a local reason: calls switched off, or the
    /// satellite muted.
    pub(super) fn call_hang_up(&mut self, reason: EndReason) {
        let effects = self.call.hang_up(Instant::now(), reason);
        self.run_call(effects);
    }

    /// The request's reply has played, or there was none: the caller's
    /// ringback starts, and its microphone opens after the reply (ADR 0037).
    pub(super) fn call_reply_done(&mut self) {
        let effects = self.call.reply_done(Instant::now());
        self.run_call(effects);
    }
}

/// A fresh call id, or none when the system's random source fails.
fn new_call_id() -> Option<CallId> {
    let mut id = [0u8; 16];
    SystemRandom::new().fill(&mut id).ok()?;
    Some(id)
}

/// Plays `clip` again and again, a pause between, until the task is
/// aborted. The first wait is for `first` (ADR 0037).
async fn speaker_loop(
    speaker: Arc<Speaker>,
    clip: fn() -> Pcm,
    first: Option<oneshot::Receiver<()>>,
) {
    if let Some(said) = first {
        let _ = tokio::time::timeout(SAID_WAIT, said).await;
    }
    loop {
        if let Err(e) = speaker.play_pcm(clip()).await {
            tracing::warn!("call: the clip didn't play: {e}");
            return;
        }
        tokio::time::sleep(RING_PAUSE).await;
    }
}

/// A call's end as the metrics name it (ADR 0037).
fn end_name(reason: EndReason) -> &'static str {
    match reason {
        EndReason::HungUp => "hung_up",
        EndReason::Declined => "declined",
        EndReason::Unanswered => "unanswered",
        EndReason::AnsweredElsewhere => "answered_elsewhere",
        EndReason::Muted => "muted",
        EndReason::NoSpeech => "no_speech",
        EndReason::TimeLimit => "time_limit",
        EndReason::NoAudio => "no_audio",
        EndReason::CallsOff => "calls_off",
        EndReason::Restarting => "restarting",
        EndReason::Refused => "refused",
    }
}

/// A refused ring as the metrics name it (ADR 0037).
fn refusal_name(why: Refusal) -> &'static str {
    match why {
        Refusal::CallsOff => "calls_off",
        Refusal::Muted => "muted",
        Refusal::Busy => "busy",
        Refusal::Mode => "mode",
        Refusal::Password => "password",
        Refusal::Unavailable => "unavailable",
    }
}
