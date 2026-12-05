//! The rules of a call (ADR 0037) as a state machine that does no I/O and
//! reads no clock. Each method takes `now` and returns the [`Effect`]s the
//! caller carries out: the `PeerService` sends, the sounds, the media and the
//! log. The caller reads the network and the buttons; the machine decides
//! what they mean.

use std::time::{Duration, Instant};

pub type CallId = [u8; 16];

/// How long a ring lasts, on both sides.
pub const RING_TIME: Duration = Duration::from_secs(30);
/// How long one side may go without speech before the call ends.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(30);
/// The longest call, whoever talks.
pub const CALL_LIMIT: Duration = Duration::from_secs(600);
/// How long the callee has to speak after the wake word answered.
pub const WAKE_ANSWER_SPEECH: Duration = Duration::from_secs(5);
/// How long the call may go without audio from the other side.
pub const NO_AUDIO: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub mac: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsweredBy {
    Action,
    WakeWord,
}

/// Mirrors `PeerCallRefusal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    CallsOff,
    Muted,
    Busy,
    Mode,
    Password,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    HungUp,
    Declined,
    Unanswered,
    AnsweredElsewhere,
    Muted,
    NoSpeech,
    TimeLimit,
    NoAudio,
    CallsOff,
    Restarting,
    /// Every member the caller rang refused. Local only, never sent.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phrase {
    /// Said by the callee before it rings.
    CallFrom {
        caller: String,
        wake_word_answers: bool,
    },
    /// Said by the caller; `None` when it rang everyone.
    NoAnswer { name: Option<String> },
    /// Said by either side when the call ended for lack of audio.
    Dropped { name: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Ringing,
    Calling,
    Connected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub phase: Phase,
    pub peer: Option<Member>,
    pub everyone: bool,
    pub since: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Send `Ring`.
    Ring {
        to: Member,
        id: CallId,
        everyone: bool,
    },
    /// Send `PickUp`.
    PickUp {
        to: Member,
        id: CallId,
    },
    /// Send `HangUp`.
    HangUp {
        to: Member,
        id: CallId,
        reason: EndReason,
    },
    RingTone(bool),
    Ringback(bool),
    ConnectTone,
    EndTone,
    Say(Phrase),
    /// Pull the peer's `CallAudio` and play it; allow serving ours.
    StartMedia {
        peer: Member,
        id: CallId,
    },
    /// Our `CallAudio` sends the microphone (true) or silence (false).
    MicOpen(bool),
    StopMedia,
    /// Log a missed call.
    Missed {
        from: Member,
    },
    /// For the log line and the metrics.
    Ended {
        reason: EndReason,
    },
    /// The view changed.
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Machine {
    state: State,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
enum State {
    #[default]
    Idle,
    Calling {
        id: CallId,
        since: Instant,
        deadline: Instant,
        everyone: bool,
        rung: Vec<Rung>,
        reply_done: bool,
        /// Whether the ringback tone is playing.
        ringback: bool,
    },
    /// Ringing, or answering while the `PickUp` is in flight.
    Incoming {
        id: CallId,
        peer: Member,
        everyone: bool,
        since: Instant,
        deadline: Instant,
        answer: Option<AnsweredBy>,
    },
    Connected(Connection),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rung {
    member: Member,
    leg: Leg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leg {
    Pending,
    Ringing,
    Refused,
    Gone,
}

impl Leg {
    fn is_open(self) -> bool {
        matches!(self, Leg::Pending | Leg::Ringing)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Connection {
    id: CallId,
    peer: Member,
    everyone: bool,
    since: Instant,
    last_speech_here: Instant,
    last_speech_there: Instant,
    last_audio: Instant,
    /// Set when the wake word answered: the callee must speak by then.
    wake_deadline: Option<Instant>,
    /// The caller's microphone stays closed until its reply has ended.
    mic_held: bool,
}

impl Machine {
    /// Starts a call to `to`. Refused while this satellite is busy, and
    /// with nobody to ring.
    pub fn dial(
        &mut self,
        now: Instant,
        id: CallId,
        to: Vec<Member>,
        everyone: bool,
    ) -> Result<Vec<Effect>, Refusal> {
        if self.is_busy() {
            return Err(Refusal::Busy);
        }
        if to.is_empty() {
            return Err(Refusal::Unavailable);
        }
        let mut effects: Vec<Effect> = to
            .iter()
            .map(|member| Effect::Ring {
                to: member.clone(),
                id,
                everyone,
            })
            .collect();
        effects.push(Effect::Changed);
        let rung = to
            .into_iter()
            .map(|member| Rung {
                member,
                leg: Leg::Pending,
            })
            .collect();
        self.state = State::Calling {
            id,
            since: now,
            deadline: now + RING_TIME,
            everyone,
            rung,
            reply_done: false,
            ringback: false,
        };
        Ok(effects)
    }

    /// A member answered the `Ring`, or refused it.
    pub fn ring_result(
        &mut self,
        _now: Instant,
        mac: &str,
        id: CallId,
        result: Result<(), Refusal>,
    ) -> Vec<Effect> {
        let State::Calling { id: call, rung, .. } = &mut self.state else {
            return Vec::new();
        };
        if *call != id {
            return Vec::new();
        }
        let Some(entry) = rung
            .iter_mut()
            .find(|r| r.member.mac == mac && r.leg == Leg::Pending)
        else {
            return Vec::new();
        };
        entry.leg = if result.is_ok() {
            Leg::Ringing
        } else {
            Leg::Refused
        };
        if rung.iter().any(|r| r.leg.is_open()) {
            return self.sync_ringback();
        }
        self.end_calling(EndReason::Refused)
    }

    /// The caller's spoken reply has ended, or there was none.
    pub fn reply_done(&mut self, _now: Instant) -> Vec<Effect> {
        match &mut self.state {
            State::Calling { reply_done, .. } => {
                *reply_done = true;
                self.sync_ringback()
            }
            State::Connected(c) if c.mic_held => {
                c.mic_held = false;
                vec![Effect::ConnectTone, Effect::MicOpen(true)]
            }
            _ => Vec::new(),
        }
    }

    /// A member picked up. The first one wins; the others are hung up on.
    pub fn pick_up(&mut self, now: Instant, mac: &str, id: CallId) -> (bool, Vec<Effect>) {
        let State::Calling {
            id: call,
            everyone,
            rung,
            reply_done,
            ringback,
            ..
        } = &self.state
        else {
            return (false, Vec::new());
        };
        if *call != id {
            return (false, Vec::new());
        }
        let Some(picked) = rung
            .iter()
            .position(|r| r.member.mac == mac && r.leg.is_open())
        else {
            return (false, Vec::new());
        };

        let mut effects = Vec::new();
        for (i, r) in rung.iter().enumerate() {
            if i != picked && r.leg.is_open() {
                effects.push(Effect::HangUp {
                    to: r.member.clone(),
                    id,
                    reason: EndReason::AnsweredElsewhere,
                });
            }
        }
        if *ringback {
            effects.push(Effect::Ringback(false));
        }
        let peer = rung[picked].member.clone();
        effects.push(Effect::StartMedia {
            peer: peer.clone(),
            id,
        });
        if *reply_done {
            effects.push(Effect::ConnectTone);
            effects.push(Effect::MicOpen(true));
        }
        effects.push(Effect::Changed);

        self.state = State::Connected(Connection {
            id,
            peer,
            everyone: *everyone,
            since: now,
            last_speech_here: now,
            last_speech_there: now,
            last_audio: now,
            wake_deadline: None,
            mic_held: !*reply_done,
        });
        (true, effects)
    }

    /// A member of the group rings this satellite for call `id`.
    pub fn incoming(
        &mut self,
        now: Instant,
        from: Member,
        id: CallId,
        everyone: bool,
    ) -> Result<Vec<Effect>, Refusal> {
        match &self.state {
            State::Idle => {}
            State::Incoming { id: call, peer, .. } if *call == id && peer.mac == from.mac => {
                return Ok(Vec::new());
            }
            _ => return Err(Refusal::Busy),
        }
        let effects = vec![
            Effect::Say(Phrase::CallFrom {
                caller: from.name.clone(),
                wake_word_answers: !everyone,
            }),
            Effect::RingTone(true),
            Effect::Changed,
        ];
        self.state = State::Incoming {
            id,
            peer: from,
            everyone,
            since: now,
            deadline: now + RING_TIME,
            answer: None,
        };
        Ok(effects)
    }

    /// Someone here answered the ring. The wake word doesn't answer a ring to
    /// everyone, since it would answer a member ringing next door.
    pub fn answer(&mut self, _now: Instant, by: AnsweredBy) -> Vec<Effect> {
        let State::Incoming {
            id,
            peer,
            everyone,
            answer,
            ..
        } = &mut self.state
        else {
            return Vec::new();
        };
        if answer.is_some() || (*everyone && by == AnsweredBy::WakeWord) {
            return Vec::new();
        }
        *answer = Some(by);
        vec![
            Effect::PickUp {
                to: peer.clone(),
                id: *id,
            },
            Effect::RingTone(false),
        ]
    }

    /// The caller's answer to the `PickUp` for call `call`. An answer that
    /// arrives after that call ended, and a newer one rings, is ignored.
    pub fn pick_up_result(&mut self, now: Instant, call: CallId, connected: bool) -> Vec<Effect> {
        let State::Incoming {
            id,
            peer,
            everyone,
            answer: Some(by),
            ..
        } = &self.state
        else {
            return Vec::new();
        };
        if *id != call {
            return Vec::new();
        }
        if !connected {
            self.state = State::Idle;
            return vec![
                Effect::Ended {
                    reason: EndReason::AnsweredElsewhere,
                },
                Effect::Changed,
            ];
        }
        let wake_deadline = (*by == AnsweredBy::WakeWord).then(|| now + WAKE_ANSWER_SPEECH);
        let effects = vec![
            Effect::ConnectTone,
            Effect::StartMedia {
                peer: peer.clone(),
                id: *id,
            },
            Effect::MicOpen(true),
            Effect::Changed,
        ];
        self.state = State::Connected(Connection {
            id: *id,
            peer: peer.clone(),
            everyone: *everyone,
            since: now,
            last_speech_here: now,
            last_speech_there: now,
            last_audio: now,
            wake_deadline,
            mic_held: false,
        });
        effects
    }

    /// A local end: the button, the dashboard, mute, Calls switched off,
    /// leaving the group, or a restart.
    pub fn hang_up(&mut self, _now: Instant, reason: EndReason) -> Vec<Effect> {
        // A callee that hangs up on a ring has declined it.
        let reason = if reason == EndReason::HungUp && matches!(self.state, State::Incoming { .. })
        {
            EndReason::Declined
        } else {
            reason
        };
        let mut effects = Vec::new();
        match std::mem::take(&mut self.state) {
            State::Idle => return effects,
            State::Calling {
                id, rung, ringback, ..
            } => {
                effects.extend(
                    rung.iter()
                        .filter(|r| r.leg.is_open())
                        .map(|r| Effect::HangUp {
                            to: r.member.clone(),
                            id,
                            reason,
                        }),
                );
                if ringback {
                    effects.push(Effect::Ringback(false));
                }
            }
            State::Incoming {
                id, peer, answer, ..
            } => {
                effects.push(Effect::HangUp {
                    to: peer,
                    id,
                    reason,
                });
                if answer.is_none() {
                    effects.push(Effect::RingTone(false));
                }
            }
            State::Connected(c) => {
                effects.push(Effect::HangUp {
                    to: c.peer,
                    id: c.id,
                    reason,
                });
                effects.push(Effect::StopMedia);
                effects.push(Effect::EndTone);
            }
        }
        effects.push(Effect::Ended { reason });
        effects.push(Effect::Changed);
        effects
    }

    /// The other side hung up, or refused, or declined.
    pub fn remote_hang_up(
        &mut self,
        _now: Instant,
        mac: &str,
        id: CallId,
        reason: EndReason,
    ) -> Vec<Effect> {
        match &mut self.state {
            State::Idle => Vec::new(),
            State::Incoming { id: call, peer, .. } => {
                if *call != id || peer.mac != mac {
                    return Vec::new();
                }
                self.end_incoming(reason)
            }
            State::Calling { id: call, rung, .. } => {
                if *call != id {
                    return Vec::new();
                }
                let Some(entry) = rung.iter_mut().find(|r| r.member.mac == mac) else {
                    return Vec::new();
                };
                entry.leg = Leg::Gone;
                if rung.iter().any(|r| r.leg.is_open()) {
                    return self.sync_ringback();
                }
                self.end_calling(reason)
            }
            State::Connected(c) => {
                if c.id != id || c.peer.mac != mac {
                    return Vec::new();
                }
                self.state = State::Idle;
                vec![
                    Effect::StopMedia,
                    Effect::EndTone,
                    Effect::Ended { reason },
                    Effect::Changed,
                ]
            }
        }
    }

    pub fn speech_here(&mut self, now: Instant) -> Vec<Effect> {
        if let State::Connected(c) = &mut self.state {
            c.last_speech_here = now;
            c.wake_deadline = None;
        }
        Vec::new()
    }

    pub fn speech_there(&mut self, now: Instant) -> Vec<Effect> {
        if let State::Connected(c) = &mut self.state {
            c.last_speech_there = now;
        }
        Vec::new()
    }

    pub fn audio_there(&mut self, now: Instant) -> Vec<Effect> {
        if let State::Connected(c) = &mut self.state {
            c.last_audio = now;
        }
        Vec::new()
    }

    /// Ends whatever has run out of time.
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        match &self.state {
            State::Idle => Vec::new(),
            State::Calling { deadline, .. } if now >= *deadline => self.give_up(),
            State::Incoming { deadline, .. } if now >= *deadline => {
                self.end_incoming(EndReason::Unanswered)
            }
            State::Connected(c) => {
                let reason = if now >= c.since + CALL_LIMIT {
                    EndReason::TimeLimit
                } else if c.wake_deadline.is_some_and(|d| now >= d)
                    || now >= c.last_speech_here + SILENCE_LIMIT
                    || now >= c.last_speech_there + SILENCE_LIMIT
                {
                    EndReason::NoSpeech
                } else if now >= c.last_audio + NO_AUDIO {
                    EndReason::NoAudio
                } else {
                    return Vec::new();
                };
                self.end_connected(reason)
            }
            _ => Vec::new(),
        }
    }

    pub fn view(&self) -> Option<View> {
        match &self.state {
            State::Idle => None,
            State::Calling {
                since,
                everyone,
                rung,
                ..
            } => {
                let peer = match rung.as_slice() {
                    [only] if !everyone => Some(only.member.clone()),
                    _ => None,
                };
                Some(View {
                    phase: Phase::Calling,
                    peer,
                    everyone: *everyone,
                    since: *since,
                })
            }
            State::Incoming {
                peer,
                everyone,
                since,
                ..
            } => Some(View {
                phase: Phase::Ringing,
                peer: Some(peer.clone()),
                everyone: *everyone,
                since: *since,
            }),
            State::Connected(c) => Some(View {
                phase: Phase::Connected,
                peer: Some(c.peer.clone()),
                everyone: c.everyone,
                since: c.since,
            }),
        }
    }

    pub fn is_busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The call the `CallAudio` stream may serve.
    pub fn connected(&self) -> Option<(CallId, &Member)> {
        match &self.state {
            State::Connected(c) => Some((c.id, &c.peer)),
            _ => None,
        }
    }

    /// The earliest time `tick` could change something.
    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.state {
            State::Idle => None,
            State::Calling { deadline, .. } | State::Incoming { deadline, .. } => Some(*deadline),
            State::Connected(c) => [
                Some(c.since + CALL_LIMIT),
                c.wake_deadline,
                Some(c.last_speech_here + SILENCE_LIMIT),
                Some(c.last_speech_there + SILENCE_LIMIT),
                Some(c.last_audio + NO_AUDIO),
            ]
            .into_iter()
            .flatten()
            .min(),
        }
    }

    /// Keeps the ringback tone in step with the ringing members.
    fn sync_ringback(&mut self) -> Vec<Effect> {
        let State::Calling {
            rung,
            reply_done,
            ringback,
            ..
        } = &mut self.state
        else {
            return Vec::new();
        };
        let want = *reply_done && rung.iter().any(|r| r.leg == Leg::Ringing);
        if want == *ringback {
            return Vec::new();
        }
        *ringback = want;
        vec![Effect::Ringback(want)]
    }

    /// The caller's call ends because no member is left to ring.
    fn end_calling(&mut self, reason: EndReason) -> Vec<Effect> {
        let State::Calling { ringback, .. } = &self.state else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if *ringback {
            effects.push(Effect::Ringback(false));
        }
        self.state = State::Idle;
        effects.push(Effect::Ended { reason });
        effects.push(Effect::Changed);
        effects
    }

    /// The caller's ring ran out: hang up on everyone still open.
    fn give_up(&mut self) -> Vec<Effect> {
        let State::Calling {
            id,
            everyone,
            rung,
            ringback,
            ..
        } = &self.state
        else {
            return Vec::new();
        };
        let mut effects: Vec<Effect> = rung
            .iter()
            .filter(|r| r.leg.is_open())
            .map(|r| Effect::HangUp {
                to: r.member.clone(),
                id: *id,
                reason: EndReason::Unanswered,
            })
            .collect();
        if *ringback {
            effects.push(Effect::Ringback(false));
        }
        let name = match rung.as_slice() {
            [only] if !everyone => Some(only.member.name.clone()),
            _ => None,
        };
        effects.push(Effect::Say(Phrase::NoAnswer { name }));
        effects.push(Effect::Ended {
            reason: EndReason::Unanswered,
        });
        effects.push(Effect::Changed);
        self.state = State::Idle;
        effects
    }

    /// The callee's call ends before it was connected. Only a call nobody
    /// answered counts as missed.
    fn end_incoming(&mut self, reason: EndReason) -> Vec<Effect> {
        let State::Incoming { peer, answer, .. } = &self.state else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if answer.is_none() {
            effects.push(Effect::RingTone(false));
        }
        if reason == EndReason::Unanswered {
            effects.push(Effect::Missed { from: peer.clone() });
        }
        self.state = State::Idle;
        effects.push(Effect::Ended { reason });
        effects.push(Effect::Changed);
        effects
    }

    fn end_connected(&mut self, reason: EndReason) -> Vec<Effect> {
        let State::Connected(c) = &self.state else {
            return Vec::new();
        };
        let mut effects = vec![Effect::HangUp {
            to: c.peer.clone(),
            id: c.id,
            reason,
        }];
        if reason == EndReason::NoAudio {
            effects.push(Effect::Say(Phrase::Dropped {
                name: c.peer.name.clone(),
            }));
        }
        self.state = State::Idle;
        effects.push(Effect::StopMedia);
        effects.push(Effect::EndTone);
        effects.push(Effect::Ended { reason });
        effects.push(Effect::Changed);
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: CallId = [7; 16];

    fn member(name: &str) -> Member {
        Member {
            mac: format!("mac-{name}"),
            name: name.to_string(),
        }
    }

    /// A caller that rang `Hall` and is connected to it, with the reply done.
    fn connected_caller(t0: Instant) -> Machine {
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.reply_done(t0);
        assert!(m.pick_up(t0, "mac-Hall", ID).0);
        m
    }

    /// A callee that `Hall` rang, answered by Action and connected.
    fn connected_callee(t0: Instant) -> Machine {
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        m.pick_up_result(t0, ID, true);
        m
    }

    #[test]
    fn dial_rings_each_member_and_shows_calling() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        let effects = m
            .dial(t0, ID, vec![member("Hall"), member("Attic")], false)
            .unwrap();
        assert_eq!(
            effects,
            vec![
                Effect::Ring {
                    to: member("Hall"),
                    id: ID,
                    everyone: false,
                },
                Effect::Ring {
                    to: member("Attic"),
                    id: ID,
                    everyone: false,
                },
                Effect::Changed,
            ]
        );
        assert_eq!(
            m.view(),
            Some(View {
                phase: Phase::Calling,
                peer: None,
                everyone: false,
                since: t0,
            })
        );
        assert_eq!(m.next_deadline(), Some(t0 + RING_TIME));
    }

    #[test]
    fn dial_to_one_member_names_the_peer() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert_eq!(m.view().unwrap().peer, Some(member("Hall")));
    }

    #[test]
    fn dial_to_everyone_names_no_peer() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], true).unwrap();
        let view = m.view().unwrap();
        assert_eq!(view.peer, None);
        assert!(view.everyone);
    }

    #[test]
    fn dial_while_busy_is_refused() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert!(m.is_busy());
        assert_eq!(
            m.dial(t0, [8; 16], vec![member("Attic")], false),
            Err(Refusal::Busy)
        );
    }

    #[test]
    fn ring_accepted_before_the_reply_starts_ringback_when_the_reply_ends() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert_eq!(m.ring_result(t0, "mac-Hall", ID, Ok(())), vec![]);
        assert_eq!(m.reply_done(t0), vec![Effect::Ringback(true)]);
    }

    #[test]
    fn ring_accepted_after_the_reply_starts_ringback() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert_eq!(m.reply_done(t0), vec![]);
        assert_eq!(
            m.ring_result(t0, "mac-Hall", ID, Ok(())),
            vec![Effect::Ringback(true)]
        );
    }

    #[test]
    fn a_second_ringing_member_does_not_restart_ringback() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        m.reply_done(t0);
        assert_eq!(
            m.ring_result(t0, "mac-Hall", ID, Ok(())),
            vec![Effect::Ringback(true)]
        );
        assert_eq!(m.ring_result(t0, "mac-Attic", ID, Ok(())), vec![]);
    }

    #[test]
    fn a_second_reply_done_does_not_restart_ringback() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        assert_eq!(m.reply_done(t0), vec![Effect::Ringback(true)]);
        assert_eq!(m.reply_done(t0), vec![]);
    }

    #[test]
    fn refused_by_the_only_member_ends_the_call() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert_eq!(
            m.ring_result(t0, "mac-Hall", ID, Err(Refusal::Muted)),
            vec![
                Effect::Ended {
                    reason: EndReason::Refused,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn refused_by_everyone_ends_the_call_when_the_last_one_refuses() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        assert_eq!(
            m.ring_result(t0, "mac-Hall", ID, Err(Refusal::Busy)),
            vec![]
        );
        assert_eq!(
            m.ring_result(t0, "mac-Attic", ID, Err(Refusal::Busy)),
            vec![
                Effect::Ended {
                    reason: EndReason::Refused,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_refusal_while_another_member_still_rings_keeps_calling() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        assert_eq!(
            m.ring_result(t0, "mac-Hall", ID, Err(Refusal::Muted)),
            vec![]
        );
        assert_eq!(m.ring_result(t0, "mac-Attic", ID, Ok(())), vec![]);
        assert_eq!(m.view().unwrap().phase, Phase::Calling);
    }

    #[test]
    fn a_ring_result_for_an_unknown_call_or_member_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        assert_eq!(m.ring_result(t0, "mac-Hall", [8; 16], Ok(())), vec![]);
        assert_eq!(m.ring_result(t0, "mac-Nobody", ID, Ok(())), vec![]);
        assert_eq!(m.reply_done(t0), vec![]);
        assert_eq!(m.view().unwrap().phase, Phase::Calling);
    }

    #[test]
    fn the_first_pick_up_wins_and_the_others_are_hung_up_on() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.ring_result(t0, "mac-Attic", ID, Ok(()));
        m.reply_done(t0);
        assert_eq!(
            m.pick_up(t0, "mac-Hall", ID),
            (
                true,
                vec![
                    Effect::HangUp {
                        to: member("Attic"),
                        id: ID,
                        reason: EndReason::AnsweredElsewhere,
                    },
                    Effect::Ringback(false),
                    Effect::StartMedia {
                        peer: member("Hall"),
                        id: ID,
                    },
                    Effect::ConnectTone,
                    Effect::MicOpen(true),
                    Effect::Changed,
                ]
            )
        );
        assert_eq!(m.view().unwrap().phase, Phase::Connected);
        assert_eq!(m.connected(), Some((ID, &member("Hall"))));
    }

    #[test]
    fn a_pick_up_while_the_reply_plays_holds_the_microphone_until_the_reply_ends() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        assert_eq!(
            m.pick_up(t0, "mac-Hall", ID),
            (
                true,
                vec![
                    Effect::StartMedia {
                        peer: member("Hall"),
                        id: ID,
                    },
                    Effect::Changed,
                ]
            )
        );
        assert_eq!(
            m.reply_done(t0),
            vec![Effect::ConnectTone, Effect::MicOpen(true)]
        );
        assert_eq!(m.reply_done(t0), vec![]);
    }

    #[test]
    fn a_pick_up_after_the_call_ended_returns_false() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.tick(t0 + RING_TIME);
        assert_eq!(m.pick_up(t0, "mac-Hall", ID), (false, vec![]));
    }

    #[test]
    fn a_pick_up_by_a_member_not_rung_or_already_refused_returns_false() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        m.ring_result(t0, "mac-Attic", ID, Err(Refusal::Muted));
        assert_eq!(m.pick_up(t0, "mac-Nobody", ID), (false, vec![]));
        assert_eq!(m.pick_up(t0, "mac-Attic", ID), (false, vec![]));
        assert_eq!(m.view().unwrap().phase, Phase::Calling);
    }

    #[test]
    fn an_incoming_ring_says_who_is_calling_and_rings() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        let effects = m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            effects,
            vec![
                Effect::Say(Phrase::CallFrom {
                    caller: "Hall".to_string(),
                    wake_word_answers: true,
                }),
                Effect::RingTone(true),
                Effect::Changed,
            ]
        );
        assert_eq!(
            m.view(),
            Some(View {
                phase: Phase::Ringing,
                peer: Some(member("Hall")),
                everyone: false,
                since: t0,
            })
        );
        assert_eq!(m.next_deadline(), Some(t0 + RING_TIME));
    }

    #[test]
    fn a_ring_to_everyone_does_not_offer_the_wake_word() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        let effects = m.incoming(t0, member("Hall"), ID, true).unwrap();
        assert_eq!(
            effects[0],
            Effect::Say(Phrase::CallFrom {
                caller: "Hall".to_string(),
                wake_word_answers: false,
            })
        );
    }

    #[test]
    fn the_same_ring_again_from_the_same_member_is_ignored() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(m.incoming(t0, member("Hall"), ID, false), Ok(vec![]));
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(m.incoming(t0, member("Hall"), ID, false), Ok(vec![]));
    }

    #[test]
    fn an_incoming_ring_while_busy_is_refused() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.incoming(t0, member("Attic"), [8; 16], false),
            Err(Refusal::Busy)
        );
        assert_eq!(
            m.incoming(t0, member("Hall"), [8; 16], false),
            Err(Refusal::Busy)
        );
        assert_eq!(
            m.incoming(t0, member("Attic"), ID, false),
            Err(Refusal::Busy)
        );
        assert_eq!(
            m.dial(t0, [9; 16], vec![member("Attic")], false),
            Err(Refusal::Busy)
        );
    }

    #[test]
    fn answering_by_action_picks_up_and_stops_the_ring() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.answer(t0, AnsweredBy::Action),
            vec![
                Effect::PickUp {
                    to: member("Hall"),
                    id: ID,
                },
                Effect::RingTone(false),
            ]
        );
        assert_eq!(m.view().unwrap().phase, Phase::Ringing);
    }

    #[test]
    fn the_wake_word_answers_a_call_to_one() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.answer(t0, AnsweredBy::WakeWord),
            vec![
                Effect::PickUp {
                    to: member("Hall"),
                    id: ID,
                },
                Effect::RingTone(false),
            ]
        );
    }

    #[test]
    fn the_wake_word_does_not_answer_a_ring_to_everyone() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, true).unwrap();
        assert_eq!(m.answer(t0, AnsweredBy::WakeWord), vec![]);
        assert_eq!(m.view().unwrap().phase, Phase::Ringing);
        assert_eq!(
            m.answer(t0, AnsweredBy::Action),
            vec![
                Effect::PickUp {
                    to: member("Hall"),
                    id: ID,
                },
                Effect::RingTone(false),
            ]
        );
    }

    #[test]
    fn a_second_answer_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(m.answer(t0, AnsweredBy::Action), vec![]);
    }

    #[test]
    fn a_pick_up_result_connected_opens_the_call() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(
            m.pick_up_result(t0, ID, true),
            vec![
                Effect::ConnectTone,
                Effect::StartMedia {
                    peer: member("Hall"),
                    id: ID,
                },
                Effect::MicOpen(true),
                Effect::Changed,
            ]
        );
        assert_eq!(m.view().unwrap().phase, Phase::Connected);
        assert_eq!(m.connected(), Some((ID, &member("Hall"))));
    }

    #[test]
    fn a_pick_up_result_not_connected_ends_as_answered_elsewhere() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(
            m.pick_up_result(t0, ID, false),
            vec![
                Effect::Ended {
                    reason: EndReason::AnsweredElsewhere,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_pick_up_result_for_another_call_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(m.pick_up_result(t0, [9; 16], true), vec![]);
        assert_eq!(m.view().unwrap().phase, Phase::Ringing);
    }

    #[test]
    fn a_call_to_nobody_is_refused() {
        let mut m = Machine::default();
        assert_eq!(
            m.dial(Instant::now(), ID, vec![], true),
            Err(Refusal::Unavailable)
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_pick_up_result_without_a_pick_up_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(m.pick_up_result(t0, ID, true), vec![]);
        assert_eq!(m.view().unwrap().phase, Phase::Ringing);
    }

    #[test]
    fn hanging_up_while_idle_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        assert_eq!(m.hang_up(t0, EndReason::HungUp), vec![]);
    }

    #[test]
    fn hanging_up_as_the_caller_tells_each_member_still_open() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(
            t0,
            ID,
            vec![member("Hall"), member("Attic"), member("Den")],
            false,
        )
        .unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.ring_result(t0, "mac-Attic", ID, Err(Refusal::Busy));
        m.reply_done(t0);
        assert_eq!(
            m.hang_up(t0, EndReason::HungUp),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::HungUp,
                },
                Effect::HangUp {
                    to: member("Den"),
                    id: ID,
                    reason: EndReason::HungUp,
                },
                Effect::Ringback(false),
                Effect::Ended {
                    reason: EndReason::HungUp,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn hanging_up_on_a_ring_declines_it() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.hang_up(t0, EndReason::HungUp),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::Declined,
                },
                Effect::RingTone(false),
                Effect::Ended {
                    reason: EndReason::Declined,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn hanging_up_while_answering_declines_without_stopping_the_ring_again() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(
            m.hang_up(t0, EndReason::HungUp),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::Declined,
                },
                Effect::Ended {
                    reason: EndReason::Declined,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn hanging_up_on_a_ring_with_a_reason_sends_that_reason() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.hang_up(t0, EndReason::Muted),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::Muted,
                },
                Effect::RingTone(false),
                Effect::Ended {
                    reason: EndReason::Muted,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn hanging_up_while_connected_stops_the_call() {
        let t0 = Instant::now();
        let mut m = connected_callee(t0);
        assert_eq!(
            m.hang_up(t0, EndReason::HungUp),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::HungUp,
                },
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::HungUp,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_remote_hang_up_from_the_wrong_member_or_call_does_nothing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.remote_hang_up(t0, "mac-Attic", ID, EndReason::HungUp),
            vec![]
        );
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", [8; 16], EndReason::HungUp),
            vec![]
        );
        assert!(m.is_busy());
    }

    #[test]
    fn an_unanswered_hang_up_misses_the_call_while_ringing() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", ID, EndReason::Unanswered),
            vec![
                Effect::RingTone(false),
                Effect::Missed {
                    from: member("Hall"),
                },
                Effect::Ended {
                    reason: EndReason::Unanswered,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_hang_up_while_answering_ends_without_a_missed_call() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::Action);
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", ID, EndReason::HungUp),
            vec![
                Effect::Ended {
                    reason: EndReason::HungUp,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn a_decline_by_the_only_member_ends_the_call_and_stops_ringback() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.reply_done(t0);
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", ID, EndReason::Declined),
            vec![
                Effect::Ringback(false),
                Effect::Ended {
                    reason: EndReason::Declined,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_decline_while_another_member_still_rings_keeps_calling() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.ring_result(t0, "mac-Attic", ID, Ok(()));
        m.reply_done(t0);
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", ID, EndReason::Declined),
            vec![]
        );
        assert_eq!(m.view().unwrap().phase, Phase::Calling);
        assert_eq!(
            m.remote_hang_up(t0, "mac-Attic", ID, EndReason::Declined),
            vec![
                Effect::Ringback(false),
                Effect::Ended {
                    reason: EndReason::Declined,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn a_remote_hang_up_while_connected_ends_the_call() {
        let t0 = Instant::now();
        let mut m = connected_caller(t0);
        assert_eq!(
            m.remote_hang_up(t0, "mac-Hall", ID, EndReason::HungUp),
            vec![
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::HungUp,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_ring_is_not_over_before_its_time() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(m.tick(t0 + RING_TIME - Duration::from_millis(1)), vec![]);
        assert!(m.is_busy());
    }

    #[test]
    fn a_ring_that_runs_out_is_missed_and_sends_no_hang_up() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        assert_eq!(
            m.tick(t0 + RING_TIME),
            vec![
                Effect::RingTone(false),
                Effect::Missed {
                    from: member("Hall"),
                },
                Effect::Ended {
                    reason: EndReason::Unanswered,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_caller_whose_ring_runs_out_names_the_member() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall")], false).unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        assert_eq!(
            m.tick(t0 + RING_TIME),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::Unanswered,
                },
                Effect::Say(Phrase::NoAnswer {
                    name: Some("Hall".to_string()),
                }),
                Effect::Ended {
                    reason: EndReason::Unanswered,
                },
                Effect::Changed,
            ]
        );
        assert!(!m.is_busy());
    }

    #[test]
    fn a_caller_who_rang_everyone_that_runs_out_names_no_one() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.dial(t0, ID, vec![member("Hall"), member("Attic")], true)
            .unwrap();
        m.ring_result(t0, "mac-Hall", ID, Ok(()));
        m.ring_result(t0, "mac-Attic", ID, Ok(()));
        m.reply_done(t0);
        assert_eq!(
            m.tick(t0 + RING_TIME),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::Unanswered,
                },
                Effect::HangUp {
                    to: member("Attic"),
                    id: ID,
                    reason: EndReason::Unanswered,
                },
                Effect::Ringback(false),
                Effect::Say(Phrase::NoAnswer { name: None }),
                Effect::Ended {
                    reason: EndReason::Unanswered,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn a_connected_call_ends_at_the_ten_minute_limit() {
        let t0 = Instant::now();
        let mut m = connected_callee(t0);
        for k in 1..=119 {
            let at = t0 + Duration::from_secs(5 * k);
            m.speech_here(at);
            m.speech_there(at);
            m.audio_there(at);
        }
        let before = t0 + CALL_LIMIT - Duration::from_millis(1);
        assert_eq!(m.tick(before), vec![]);
        assert_eq!(
            m.tick(t0 + CALL_LIMIT),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::TimeLimit,
                },
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::TimeLimit,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn a_wake_word_answer_ends_when_the_callee_does_not_speak_within_five_seconds() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::WakeWord);
        m.pick_up_result(t0, ID, true);
        assert_eq!(
            m.tick(t0 + WAKE_ANSWER_SPEECH),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::NoSpeech,
                },
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::NoSpeech,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn speech_at_the_callee_clears_the_wake_answer_deadline() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::WakeWord);
        m.pick_up_result(t0, ID, true);
        let two = t0 + Duration::from_secs(2);
        m.speech_here(two);
        m.audio_there(t0 + Duration::from_secs(4));
        assert_eq!(m.tick(t0 + WAKE_ANSWER_SPEECH), vec![]);
        assert!(m.is_busy());
    }

    #[test]
    fn thirty_seconds_without_speech_here_ends_the_call() {
        let t0 = Instant::now();
        let mut m = connected_caller(t0);
        for k in 1..30 {
            let at = t0 + Duration::from_secs(k);
            m.speech_there(at);
            m.audio_there(at);
        }
        assert_eq!(
            m.tick(t0 + SILENCE_LIMIT - Duration::from_millis(1)),
            vec![]
        );
        assert_eq!(
            m.tick(t0 + SILENCE_LIMIT),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::NoSpeech,
                },
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::NoSpeech,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn thirty_seconds_without_speech_there_ends_the_call() {
        let t0 = Instant::now();
        let mut m = connected_callee(t0);
        for k in 1..30 {
            let at = t0 + Duration::from_secs(k);
            m.speech_here(at);
            m.audio_there(at);
        }
        assert_eq!(
            m.tick(t0 + SILENCE_LIMIT - Duration::from_millis(1)),
            vec![]
        );
        assert_eq!(
            m.tick(t0 + SILENCE_LIMIT),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::NoSpeech,
                },
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::NoSpeech,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn five_seconds_without_audio_drops_the_call_and_says_so() {
        let t0 = Instant::now();
        let mut m = connected_callee(t0);
        for k in 1..5 {
            let at = t0 + Duration::from_secs(k);
            m.speech_here(at);
            m.speech_there(at);
        }
        assert_eq!(m.tick(t0 + NO_AUDIO - Duration::from_millis(1)), vec![]);
        assert_eq!(
            m.tick(t0 + NO_AUDIO),
            vec![
                Effect::HangUp {
                    to: member("Hall"),
                    id: ID,
                    reason: EndReason::NoAudio,
                },
                Effect::Say(Phrase::Dropped {
                    name: "Hall".to_string(),
                }),
                Effect::StopMedia,
                Effect::EndTone,
                Effect::Ended {
                    reason: EndReason::NoAudio,
                },
                Effect::Changed,
            ]
        );
    }

    #[test]
    fn next_deadline_is_the_earliest_limit_of_the_call() {
        let t0 = Instant::now();
        let mut m = Machine::default();
        assert_eq!(m.next_deadline(), None);

        m.incoming(t0, member("Hall"), ID, false).unwrap();
        m.answer(t0, AnsweredBy::WakeWord);
        m.pick_up_result(t0, ID, true);
        assert_eq!(m.next_deadline(), Some(t0 + WAKE_ANSWER_SPEECH));

        let two = t0 + Duration::from_secs(2);
        m.speech_here(two);
        m.speech_there(two);
        m.audio_there(two);
        assert_eq!(m.next_deadline(), Some(two + NO_AUDIO));
    }
}
