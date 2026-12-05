//! Calls between members of a satellite group (ADR 0037): one member rings
//! another, the callee answers, and both send their microphones until one
//! side ends the call.
//!
//! - [`machine`] holds the call's rules, and the Brain runs it.
//! - [`tap`] takes the microphone before the AGC, at a fixed gain, and hands
//!   each 20 ms frame to the one call that subscribes; nothing from before
//!   the answer is sent.
//! - [`Calls`] is what the Brain and `PeerService` share: the tap, the call
//!   the microphone is served to, and the group's calls to a member.
//! - [`media`] plays the other side's microphone on the live lane.
//! - [`phrases`] are the sentences a satellite says about a call.

// The rest of pinnad wires the module in step by step.
#![allow(dead_code)]

mod link;
pub mod machine;
pub mod media;
pub mod phrases;
pub mod tap;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::{oneshot, watch};

use crate::group::Group;
pub use machine::{CallId, EndReason, Member, Refusal};

/// What each member rung did with the ring: ringing, or why not.
pub type Rung = Vec<(Member, Result<(), Refusal>)>;

/// How long the status keeps a call that ended, so the dashboard can say why
/// (ADR 0037).
pub const END_SHOWN: std::time::Duration = std::time::Duration::from_secs(10);

/// A call that ended, as the status keeps it for [`END_SHOWN`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    /// The other member; `None` for a ring to every member none answered.
    pub peer: Option<Member>,
    pub everyone: bool,
    pub reason: EndReason,
    /// The member's refusal, when a call to a single member was refused.
    pub refusal: Option<Refusal>,
    pub at: std::time::Instant,
}

/// What reaches the Brain about a call, as `Input::Call`.
#[derive(Debug)]
pub enum Event {
    /// The `start_call` tool asks to ring `to`, every other member when
    /// `everyone`. `reply` gets what each member did with the ring once all
    /// of them answered, or why this satellite can't call.
    Dial {
        to: Vec<Member>,
        everyone: bool,
        reply: oneshot::Sender<Result<Rung, Refusal>>,
    },
    /// A member rings this satellite (`PeerService.Ring`). The Brain answers
    /// at once: ringing, or why not.
    Ring {
        from: Member,
        id: CallId,
        everyone: bool,
        reply: oneshot::Sender<Result<(), Refusal>>,
    },
    /// The member `mac` answered this satellite's call `id`
    /// (`PeerService.PickUp`). The reply is whether it is connected.
    PickUp {
        mac: String,
        id: CallId,
        reply: oneshot::Sender<bool>,
    },
    /// The member `mac` ended call `id` (`PeerService.HangUp`). The stream's
    /// `ended` only stops the audio: this carries why.
    HangUp {
        mac: String,
        id: CallId,
        reason: EndReason,
    },
    /// What the member `mac` answered to this satellite's `Ring`. A member
    /// that couldn't be reached refused with `Unavailable`.
    RingResult {
        mac: String,
        id: CallId,
        result: Result<(), Refusal>,
    },
    /// The caller's answer to this satellite's `PickUp`: false also when it
    /// couldn't be reached.
    PickUpResult { id: CallId, connected: bool },
    /// What the call's audio says, either way.
    Media { id: CallId, note: MediaNote },
}

/// What the call's audio tells the Brain, for the call's limits. Each comes
/// at most about once a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaNote {
    /// The microphone here carries speech.
    SpeechHere,
    /// The other side's audio carries speech.
    SpeechThere,
    /// Audio from the other side arrived.
    AudioThere,
}

/// The call this satellite's microphone is served to, set by the Brain:
/// `PeerService.CallAudio` serves only this member, only this call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Serving {
    pub id: CallId,
    pub mac: String,
    /// Whether the stream carries the microphone, or silence: the caller's
    /// microphone opens only once its reply has played (ADR 0037).
    pub mic_open: bool,
}

/// What the Brain and `PeerService` share about calls.
pub struct Calls {
    pub tap: tap::CallTap,
    serving: watch::Sender<Option<Serving>>,
    /// The satellite group, once main has built it.
    group: OnceLock<Arc<Group>>,
    /// The Brain's machine runs a call, so an update waits and a baby monitor
    /// can't start (ADR 0037).
    busy: AtomicBool,
    /// Chunks the call dropped, sending and receiving, for the line at its
    /// end (ADR 0037).
    dropped_sent: AtomicU64,
    dropped_received: AtomicU64,
}

impl Calls {
    /// `gain_db` is the board's fixed microphone gain, as the baby monitor's
    /// (ADR 0046).
    pub fn new(gain_db: f32) -> Calls {
        Calls {
            tap: tap::CallTap::new(gain_db),
            serving: watch::Sender::new(None),
            group: OnceLock::new(),
            busy: AtomicBool::new(false),
            dropped_sent: AtomicU64::new(0),
            dropped_received: AtomicU64::new(0),
        }
    }

    /// `chunks` of this satellite's microphone were dropped before they were
    /// sent: the member read too slowly.
    pub fn dropped_sending(&self, chunks: u64) {
        self.dropped_sent.fetch_add(chunks, Ordering::Relaxed);
    }

    /// The member reported `chunks` of its microphone dropped before it sent
    /// them to this satellite.
    pub fn dropped_receiving(&self, chunks: u64) {
        self.dropped_received.fetch_add(chunks, Ordering::Relaxed);
    }

    /// The chunks dropped sending and receiving since the last call, which
    /// start again from zero.
    pub fn take_dropped(&self) -> (u64, u64) {
        (
            self.dropped_sent.swap(0, Ordering::Relaxed),
            self.dropped_received.swap(0, Ordering::Relaxed),
        )
    }

    /// Whether a call is ringing, calling or connected here. The Brain keeps
    /// it in step with its machine.
    pub fn set_busy(&self, busy: bool) {
        self.busy.store(busy, Ordering::SeqCst);
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub fn set_group(&self, group: Arc<Group>) {
        let _ = self.group.set(group);
    }

    pub fn group(&self) -> Option<&Arc<Group>> {
        self.group.get()
    }

    /// Serve the microphone to `serving`, or to no one.
    pub fn serve(&self, serving: Option<Serving>) {
        self.serving.send_if_modified(|now| {
            let changed = *now != serving;
            *now = serving;
            changed
        });
    }

    pub fn serving(&self) -> watch::Receiver<Option<Serving>> {
        self.serving.subscribe()
    }
}

impl Default for Calls {
    fn default() -> Calls {
        Calls::new(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_s_dropped_chunks_are_taken_once() {
        let calls = Calls::new(0.0);
        calls.dropped_sending(3);
        calls.dropped_receiving(2);
        calls.dropped_receiving(1);
        assert_eq!(calls.take_dropped(), (3, 3));
        assert_eq!(calls.take_dropped(), (0, 0));
    }
}
