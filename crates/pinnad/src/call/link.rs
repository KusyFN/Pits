//! The calls a satellite makes to another member about a call (ADR 0037):
//! `Ring`, `PickUp` and `HangUp` over the group's mutual TLS, for the Brain.
//! Each takes the member's addresses from the search, as `send_message`
//! does (ADR 0026). The mapping between the wire's enums and the call's own
//! lives here too, so both ends read the same words.

use std::sync::Arc;

use pinna_api::{PeerCallEndReason, PeerCallRefusal};

use super::{CallId, Calls, EndReason, Member, Refusal};
use crate::group::Group;
use crate::group::client::To;
use crate::group::persisted::Joined;

impl Calls {
    /// The group, the group's list and the address of the member `mac`, from
    /// the search. None without a group, or when the search doesn't list the
    /// member.
    pub(super) fn member(&self, mac: &str) -> Option<(Arc<Group>, Joined, To)> {
        let group = self.group()?.clone();
        let joined = group.service().group().joined?;
        let seen = group.seen();
        let found = seen.by_mac(mac)?;
        Some((group.clone(), joined, To::heard(found)))
    }

    /// Ring `to` for call `id`. A member that can't be reached, or answers
    /// with something this satellite can't read, refused as `Unavailable`.
    pub async fn ring(&self, to: &Member, id: CallId, everyone: bool) -> Result<(), Refusal> {
        let Some((group, joined, address)) = self.member(&to.mac) else {
            tracing::info!(
                "call: {} isn't listed in the search, so it can't be rung",
                to.name
            );
            return Err(Refusal::Unavailable);
        };
        match group
            .ring(
                &address,
                &joined,
                &to.mac,
                id,
                everyone,
                group.limits().call,
            )
            .await
        {
            Ok(answer) if answer.ringing => Ok(()),
            Ok(answer) => {
                let refusal = answer
                    .refusal
                    .as_known()
                    .map_or(Refusal::Unavailable, Refusal::from);
                tracing::info!("call: {} didn't ring, {}", to.name, refusal.words());
                Err(refusal)
            }
            Err(failed) => {
                tracing::info!("call: ringing {} failed: {failed}", to.name);
                Err(Refusal::Unavailable)
            }
        }
    }

    /// Tell the caller `to` that someone here answered call `id`. Whether
    /// the call is connected; false when the caller can't be reached.
    pub async fn pick_up(&self, to: &Member, id: CallId) -> bool {
        let Some((group, joined, address)) = self.member(&to.mac) else {
            tracing::info!(
                "call: {} isn't listed in the search, so it can't be answered",
                to.name
            );
            return false;
        };
        match group
            .pick_up(&address, &joined, &to.mac, id, group.limits().call)
            .await
        {
            Ok(answer) => answer.connected,
            Err(failed) => {
                tracing::info!("call: answering {} failed: {failed}", to.name);
                false
            }
        }
    }

    /// Tell `to` that call `id` ended, and why. A member that can't be
    /// reached is logged and left: its own limits end the call there.
    pub async fn hang_up(&self, to: &Member, id: CallId, reason: EndReason) {
        let Some((group, joined, address)) = self.member(&to.mac) else {
            tracing::info!(
                "call: {} isn't listed in the search, so it isn't told",
                to.name
            );
            return;
        };
        if let Err(failed) = group
            .hang_up(
                &address,
                &joined,
                &to.mac,
                id,
                reason.into(),
                group.limits().call,
            )
            .await
        {
            tracing::info!("call: telling {} the call ended failed: {failed}", to.name);
        }
    }
}

impl Refusal {
    /// Why a member refused, in words for a log line.
    pub fn words(self) -> &'static str {
        match self {
            Self::CallsOff => "its Calls switch is off",
            Self::Muted => "its microphones are off",
            Self::Busy => "it is busy",
            Self::Mode => "it is in Home Assistant mode",
            Self::Password => "it has a dashboard password and the caller doesn't",
            Self::Unavailable => "it can't take a call now",
        }
    }
}

impl From<Refusal> for PeerCallRefusal {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::CallsOff => Self::PEER_CALL_REFUSAL_CALLS_OFF,
            Refusal::Muted => Self::PEER_CALL_REFUSAL_MUTED,
            Refusal::Busy => Self::PEER_CALL_REFUSAL_BUSY,
            Refusal::Mode => Self::PEER_CALL_REFUSAL_MODE,
            Refusal::Password => Self::PEER_CALL_REFUSAL_PASSWORD,
            Refusal::Unavailable => Self::PEER_CALL_REFUSAL_UNAVAILABLE,
        }
    }
}

/// Unspecified, or a value this satellite doesn't know, reads as unavailable:
/// the caller can't tell why, so it says that much.
impl From<PeerCallRefusal> for Refusal {
    fn from(refusal: PeerCallRefusal) -> Self {
        match refusal {
            PeerCallRefusal::PEER_CALL_REFUSAL_CALLS_OFF => Self::CallsOff,
            PeerCallRefusal::PEER_CALL_REFUSAL_MUTED => Self::Muted,
            PeerCallRefusal::PEER_CALL_REFUSAL_BUSY => Self::Busy,
            PeerCallRefusal::PEER_CALL_REFUSAL_MODE => Self::Mode,
            PeerCallRefusal::PEER_CALL_REFUSAL_PASSWORD => Self::Password,
            _ => Self::Unavailable,
        }
    }
}

impl From<EndReason> for PeerCallEndReason {
    fn from(reason: EndReason) -> Self {
        match reason {
            EndReason::HungUp => Self::PEER_CALL_END_REASON_HUNG_UP,
            EndReason::Declined => Self::PEER_CALL_END_REASON_DECLINED,
            EndReason::Unanswered => Self::PEER_CALL_END_REASON_UNANSWERED,
            EndReason::AnsweredElsewhere => Self::PEER_CALL_END_REASON_ANSWERED_ELSEWHERE,
            EndReason::Muted => Self::PEER_CALL_END_REASON_MUTED,
            EndReason::NoSpeech => Self::PEER_CALL_END_REASON_NO_SPEECH,
            EndReason::TimeLimit => Self::PEER_CALL_END_REASON_TIME_LIMIT,
            EndReason::NoAudio => Self::PEER_CALL_END_REASON_NO_AUDIO,
            EndReason::CallsOff => Self::PEER_CALL_END_REASON_CALLS_OFF,
            EndReason::Restarting => Self::PEER_CALL_END_REASON_RESTARTING,
            // Local only: a call whose every member refused never reached one,
            // and a hang-up says it hung up.
            EndReason::Refused => Self::PEER_CALL_END_REASON_HUNG_UP,
        }
    }
}

/// Unspecified, or a value this satellite doesn't know, reads as hung up,
/// which is what a hang-up without a reason means.
impl From<PeerCallEndReason> for EndReason {
    fn from(reason: PeerCallEndReason) -> Self {
        match reason {
            PeerCallEndReason::PEER_CALL_END_REASON_DECLINED => Self::Declined,
            PeerCallEndReason::PEER_CALL_END_REASON_UNANSWERED => Self::Unanswered,
            PeerCallEndReason::PEER_CALL_END_REASON_ANSWERED_ELSEWHERE => Self::AnsweredElsewhere,
            PeerCallEndReason::PEER_CALL_END_REASON_MUTED => Self::Muted,
            PeerCallEndReason::PEER_CALL_END_REASON_NO_SPEECH => Self::NoSpeech,
            PeerCallEndReason::PEER_CALL_END_REASON_TIME_LIMIT => Self::TimeLimit,
            PeerCallEndReason::PEER_CALL_END_REASON_NO_AUDIO => Self::NoAudio,
            PeerCallEndReason::PEER_CALL_END_REASON_CALLS_OFF => Self::CallsOff,
            PeerCallEndReason::PEER_CALL_END_REASON_RESTARTING => Self::Restarting,
            _ => Self::HungUp,
        }
    }
}
