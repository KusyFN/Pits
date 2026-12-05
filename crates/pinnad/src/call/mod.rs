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

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::{oneshot, watch};

use crate::group::Group;
pub use machine::{CallId, EndReason, Member, Refusal};

/// What each member rung did with the ring: ringing, or why not.
pub type Rung = Vec<(Member, Result<(), Refusal>)>;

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
    /// The member `mac` ended call `id` (`PeerService.HangUp`, or its
    /// `CallAudio` stream's `ended`).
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
        }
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
