//! `pinna.v1.PeerService` (ADR 0026): the calls other members of the group
//! make, served on the satellite's own TLS port (ADR 0041). Its callers are
//! satellites, not browsers. A call's key is the one its TLS handshake
//! showed: it must be the key the sender's entry in the member list holds,
//! or the sender's entry, which has none yet, takes it from a valid tag.
//!
//! `Join` is the only unsigned call. Every other call is an envelope whose
//! tag is checked before its body is read, and every answer is signed. A
//! refusal is an unsigned Connect error, so it never makes the caller forget
//! the group.
//!
//! `Deliver` hands a message to the Brain, which says it now or holds it.
//! A message this satellite won't take is a signed answer with the reason,
//! for the sender's brain to say; only a call that fails the checks above
//! is a Connect error.
//!
//! `Call` runs one of the device tools that act on the satellite, as this
//! satellite's `/mcp` would, within a time limit that keeps the answer
//! inside the caller's. It never passes a call on. A tool it won't run is a
//! signed result with the reason, as for a message.
//!
//! `Monitor` plays this satellite's baby monitor to a member over a stream,
//! and `MonitorOff` turns it off (ADR 0046). A stream ends when the monitor is
//! off, pinnad stops, the member is removed, the group is switched off or the
//! satellite leaves standalone mode. A member that doesn't read for the stall
//! limit loses its place.
//!
//! `Ring`, `PickUp` and `HangUp` hand a call's steps to the Brain, which runs
//! the call's rules (ADR 0037). `CallAudio` carries this satellite's
//! microphone to the member in the call the Brain serves, silence until the
//! Brain opens it, and ends when the Brain stops serving the call.
//!
//! With a dashboard password (ADR 0029), `Join` is accepted only inside the
//! window the owner opens on this satellite, and `Call` and `Deliver` are
//! refused from a member that has none, so nobody reaches a protected
//! satellite through an unprotected member.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use buffa::MessageField;
use connectrpc::{
    ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult, ServiceStream,
};
use futures::stream;
use pinna_api::peer_call_audio_message::Event as CallAudioEvent;
use pinna_api::peer_delivery::Outcome;
use pinna_api::peer_monitor_message::Event;
use pinna_api::{
    BabyMonitorMode, PeerCallAudioMessage, PeerCallAudioRequest, PeerCallEndReason,
    PeerCallRefusal, PeerDelivery, PeerEnvelope, PeerHangUp, PeerHello, PeerJoinRequest,
    PeerJoinResponse, PeerMemberList, PeerMessage, PeerMonitorEnd, PeerMonitorEndReason,
    PeerMonitorHeartbeat, PeerMonitorMessage, PeerMonitorRequest, PeerMonitorStarted, PeerNotes,
    PeerNotesDigest, PeerPickUp, PeerPickUpResult, PeerRing, PeerRingResult, PeerSender,
    PeerService, PeerToolCall, PeerToolResult,
};
use pinna_mcp::ToolOutput;
use pinna_vad::Vad;
use serde_json::{Map, Value};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};

use super::client::To;
use super::envelope::{self, Parts, Rpc, Unopened};
use super::exchange::unpinned;
use super::model::same_mac;
use super::notes::{NotesStore, Shared};
use super::persisted::Joined;
use super::runtime::{Change, Group, from_wire, is_member, to_wire};
use super::seal::{KEY_LEN, Key};
use super::serve::PeerKey;
use super::tls::KeyHash;
use crate::auth::{self, Auth};
use crate::call::Refusal as CallRefusal;
use crate::call::tap::{CallSubscriber, Item as CallItem};
use crate::call::{CallId, Calls, EndReason, Event as CallEvent, MediaNote, Member, Serving};
use crate::mcp::McpServer;
use crate::monitor::BabyMonitor;
use crate::monitor::tap::{self, Item, Refused, Subscriber};
use crate::settings::Mode;
use crate::standalone::service::Refusal;
use crate::tools::{self, BRAIN_RESERVE, SATELLITE};
use crate::voice::{Delivery, Input, Taken, messages};

/// The refusal of a call for a group this satellite isn't in. A member reads
/// this exact refusal of its `GetGroup`, with the search, as the sign that
/// the other satellite left (ADR 0026).
pub const NOT_IN_THIS_GROUP: &str = "This satellite is not in this group.";
const BAD_TAG: &str = "The call isn't signed with the group's key.";
const NO_NOTES_STORE: &str = "This satellite can't keep notes for everyone yet.";
const NOTES_OFF: &str = "Share notes in the group is off on this satellite.";
const BAD_BODY: &str = "The call's body isn't the message the call takes.";
const NOT_A_MEMBER: &str = "The caller isn't a member of this group.";
const BAD_KEY: &str = "The group's key isn't 32 bytes.";
const ADDING: &str = "This satellite is adding another one. Try again in a moment.";
const JOINING: &str = "This satellite is joining a group. Try again in a moment.";
const JOIN_CLOSED: &str = "This satellite has a dashboard password. On its dashboard, open Satellite group and choose Allow adding to a group, then add it again.";
const EMPTY: &str = "The message is empty.";
const NOT_JSON: &str = "The call's arguments aren't JSON.";
const NO_KEY_SHOWN: &str = "The call didn't show a TLS key.";
const NO_BABY_MONITOR: &str = "This satellite can't play a baby monitor.";
const BAD_MODE: &str = "The baby monitor's mode is neither On noise nor Always.";
const BAD_NONCE: &str = "The stream's nonce isn't 16 bytes.";
const BAD_CALL_ID: &str = "The call's id isn't 16 bytes.";
const NO_CALLS: &str = "This satellite can't carry a call's audio.";
/// The refusal of a stream for a satellite that isn't in standalone mode.
const HOME_ASSISTANT_MODE: &str =
    "is in Home Assistant mode. A baby monitor needs standalone mode.";
/// The nonce a stream's messages carry (ADR 0046).
const NONCE_LEN: usize = 16;
/// The rate of the audio: 16 kHz, mono. Calls and baby monitors both use it.
pub const SAMPLE_RATE: u32 = 16_000;
/// Messages a stream holds for its member. Audio the member is too slow for
/// is dropped in the baby monitor's queue, which reports it as a gap, so this
/// stays small.
const STREAM_CHANNEL: usize = 4;
/// How often a stream says how the room is.
const HEARTBEAT: Duration = Duration::from_secs(1);
/// How long a call waits for the Brain's answer to a ring or a pick-up
/// (ADR 0037): the answer comes at once unless the Brain's queue is stuck.
const CALL_REPLY: Duration = Duration::from_secs(2);
/// One call-audio frame: 20 ms at 16 kHz (ADR 0037).
const FRAME: Duration = Duration::from_millis(20);
const FRAME_SAMPLES: usize = 320;

/// Requests and messages are a member list at most: far below the default
/// 4 MiB, and `Join` is open to anyone on the LAN.
const MAX_BODY: usize = 64 * 1024;

pub struct PeerApi {
    group: Arc<Group>,
    /// The Brain's queue, for the messages it says.
    brain: Option<mpsc::Sender<Input>>,
    /// The device tools as `/mcp` runs them, for the other members' calls.
    tools: Option<Arc<McpServer>>,
    /// Where the owner allows a `Join` (ADR 0029). Without it, a satellite
    /// with a password accepts none.
    auth: Option<Arc<Auth>>,
    /// This satellite's baby monitor (ADR 0046). Without it, both of its
    /// calls are refused.
    monitor: Option<Arc<BabyMonitor>>,
    /// The call the microphone is served to (ADR 0037). Without it,
    /// `CallAudio` is refused.
    calls: Option<Arc<Calls>>,
}

impl PeerApi {
    pub fn new(group: Arc<Group>) -> Self {
        Self {
            group,
            brain: None,
            tools: None,
            auth: None,
            monitor: None,
            calls: None,
        }
    }

    /// Serve the calls between members from `calls` (ADR 0037).
    pub fn with_calls(mut self, calls: Arc<Calls>) -> Self {
        self.calls = Some(calls);
        self
    }

    fn calls(&self) -> Result<&Arc<Calls>, ConnectError> {
        self.calls
            .as_ref()
            .ok_or_else(|| ConnectError::unimplemented(NO_CALLS))
    }

    /// Serve the baby monitor's calls from `monitor` (ADR 0046).
    pub fn with_monitor(mut self, monitor: Arc<BabyMonitor>) -> Self {
        self.monitor = Some(monitor);
        self
    }

    fn baby_monitor(&self) -> Result<&Arc<BabyMonitor>, ConnectError> {
        self.monitor
            .as_ref()
            .ok_or_else(|| ConnectError::unimplemented(NO_BABY_MONITOR))
    }

    /// Take the owner's say on a `Join` from `auth` (ADR 0029).
    pub fn with_auth(mut self, auth: Arc<Auth>) -> Self {
        self.auth = Some(auth);
        self
    }

    /// Whether this satellite takes a `Join` now: without a password the
    /// switch is consent, with one the owner has to allow it first.
    fn join_allowed(&self) -> bool {
        !auth::has_password(&self.group.service().dashboard())
            || self
                .auth
                .as_ref()
                .is_some_and(|auth| auth.group_join_open())
    }

    /// Why a call from a member whose facts are `sender` is refused: this
    /// satellite has a password and the member doesn't (ADR 0029). Worded
    /// for the caller's owner, who is the one who can fix it.
    fn password_refusal(&self, sender: &PeerSender) -> Option<String> {
        (auth::has_password(&self.group.service().dashboard()) && !sender.has_password).then(|| {
            format!(
                "{} has a dashboard password and this satellite doesn't. Set one on this satellite first.",
                self.group.own_name()
            )
        })
    }

    /// Hand messages from the other members to the Brain on `inputs`.
    /// Without it, every message is refused.
    pub fn with_brain(mut self, inputs: mpsc::Sender<Input>) -> Self {
        self.brain = Some(inputs);
        self
    }

    /// Run the other members' tool calls as `/mcp` runs its own. Without
    /// it, every call is refused.
    pub fn with_tools(mut self, tools: Arc<McpServer>) -> Self {
        self.tools = Some(tools);
        self
    }

    /// What this satellite does with a call of `tool` from the member named
    /// `from`, which may take `within`: the tool's result, or why it won't
    /// run it. The checks come in the order the owner can act on them.
    async fn run(
        &self,
        from: &str,
        sender: &PeerSender,
        tool: &str,
        arguments: &str,
        within: Duration,
    ) -> ToolOutput {
        let name = self.group.own_name();
        // A name from the wire is repeated only when it is a tool's.
        let shown = tools::device_tool_name(tool).unwrap_or("that tool");
        let refused = |why: String| {
            tracing::info!("satellite group: {from} asked for {shown}: refused: {why}");
            ToolOutput::error(why)
        };
        if let Some(why) = self.password_refusal(sender) {
            return refused(why);
        }
        let mode = self.group.status().mode;
        if mode == Mode::HomeAssistant && tools::is_timer_tool(tool) {
            return refused(format!(
                "Timers on {name} are Home Assistant's: it is in Home Assistant mode."
            ));
        }
        if !self.group.service().group().control {
            return refused(format!("Control from the group is off on {name}."));
        }
        if !tools::runs_for_group(tool) {
            return refused(format!("{name} doesn't run {shown} for another satellite."));
        }
        let args = if arguments.trim().is_empty() {
            Value::Object(Map::new())
        } else {
            match serde_json::from_str::<Value>(arguments) {
                Ok(args) => args,
                Err(_) => return refused(NOT_JSON.into()),
            }
        };
        // A member acts on itself only: a call is never passed on.
        if args.get(SATELLITE).is_some() {
            return refused(format!(
                "{name} doesn't pass calls on to another satellite."
            ));
        }
        let Some(tools) = &self.tools else {
            return refused(format!("{name} can't run tools for the group now."));
        };
        // Even a tool that times out at once may have reached the Brain.
        if within.is_zero() {
            return refused(format!(
                "{name} didn't run {shown}: checking that {from} is in the group took too long. \
                 Try again."
            ));
        }
        tools.call_for_group(tool, args, within).await
    }

    /// What this satellite does with a message from the member named
    /// `from`: the Brain's answer, or why it won't take it. The checks come
    /// in the order the owner can act on them, and the text is never part
    /// of a reason.
    async fn take(&self, from: &str, sender: &PeerSender, text: &str) -> Taken {
        let name = self.group.own_name();
        if let Some(why) = self.password_refusal(sender) {
            return Taken::Refused(why);
        }
        let refused = {
            let status = self.group.status();
            if !status.settings.group_messages() {
                Some(messages::switched_off(&name))
            } else if !status.assist.slots.tts {
                Some(messages::no_voice(&name))
            } else {
                None
            }
        };
        if let Some(why) = refused {
            return Taken::Refused(why);
        }
        let text = text.trim();
        if text.is_empty() {
            return Taken::Refused(EMPTY.into());
        }
        if text.chars().count() > crate::checks::SPEAK_MAX {
            return Taken::Refused(format!(
                "A message is at most {} characters.",
                crate::checks::SPEAK_MAX
            ));
        }
        let Some(brain) = &self.brain else {
            return Taken::Refused(format!("{name} can't take messages now."));
        };
        // A message never waits for room in the Brain's queue, and leaves
        // room for the wake word and the buttons.
        let busy = || Taken::Refused(format!("{name} is busy. Try again in a moment."));
        let stopping = || Taken::Refused(format!("{name} is restarting. Try again in a moment."));
        if brain.capacity() < crate::tools::BRAIN_RESERVE {
            return busy();
        }
        let (reply, taken) = oneshot::channel();
        let delivery = Delivery {
            from: from.to_owned(),
            text: text.to_owned(),
            reply,
        };
        match brain.try_send(Input::Message(delivery)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return busy(),
            Err(TrySendError::Closed(_)) => return stopping(),
        }
        match tokio::time::timeout(self.group.limits().deliver, taken).await {
            Ok(Ok(taken)) => taken,
            Ok(Err(_)) => stopping(),
            Err(_) => Taken::Refused(format!(
                "{name} didn't take the message in time. Try again in a moment."
            )),
        }
    }

    /// The group an envelope is for and its body, once its tag verifies and
    /// the key it was sent with is the sender's (ADR 0041).
    fn open<M: buffa::Message>(
        &self,
        rpc: Rpc,
        parts: Parts<'_>,
        key: Option<KeyHash>,
    ) -> Result<(Joined, M), ConnectError> {
        let joined = self
            .group
            .service()
            .group()
            .joined
            .ok_or_else(|| ConnectError::failed_precondition(NOT_IN_THIS_GROUP))?;
        // The key is checked before anything of the call is read (ADR 0041),
        // but after the group, so a satellite of another group still hears
        // "not in this group".
        if parts.group_id == joined.id {
            known_key(&joined, parts.sender_mac, key)?;
        }
        let (joined, body) = match envelope::open(&joined, rpc.call(), parts) {
            Ok(body) => (joined, body),
            Err(Unopened::Group) => {
                return Err(ConnectError::failed_precondition(NOT_IN_THIS_GROUP));
            }
            Err(Unopened::Tag) => return Err(ConnectError::unauthenticated(BAD_TAG)),
            Err(Unopened::Body) => return Err(ConnectError::invalid_argument(BAD_BODY)),
        };
        Ok((joined, body))
    }

    /// Pins the key `key` to the caller `mac` when its entry has none yet:
    /// its call's tag is valid, so the key is its own (ADR 0041). Returns the
    /// group as it is now.
    async fn pin_caller(&self, joined: Joined, mac: &str, key: Option<KeyHash>) -> Joined {
        let Some(key) = key else { return joined };
        if !unpinned(&joined, mac) {
            return joined;
        }
        if let Err(e) = self
            .group
            .merge(&joined.id, &[], &[], &[(mac.to_owned(), key)])
            .await
        {
            tracing::info!("satellite group: pinning the key of {mac}: {e}");
            return joined;
        }
        self.group
            .service()
            .group()
            .joined
            .filter(|now| now.id == joined.id)
            .unwrap_or(joined)
    }

    /// The notes store, once the call is from a member (ADR 0043): refused
    /// when there is none, and when *Share notes in the group* is off here.
    fn notes_store(&self) -> Result<Arc<dyn NotesStore>, ConnectError> {
        let store = self
            .group
            .notes()
            .ok_or_else(|| ConnectError::unimplemented(NO_NOTES_STORE))?;
        if !self.group.service().group().share_notes {
            return Err(ConnectError::failed_precondition(NOTES_OFF));
        }
        Ok(store)
    }

    /// An answer, signed as this satellite.
    fn answer<M: buffa::Message>(&self, joined: &Joined, rpc: Rpc, body: &M) -> PeerEnvelope {
        envelope::seal(joined, self.group.own_mac(), rpc.answer(), body)
    }

    /// The group, once the signed call from `caller` with `sender`'s facts
    /// came from a member: a caller this satellite doesn't list is learnt
    /// first, and refused if it still isn't one.
    async fn verified_member(
        &self,
        joined: Joined,
        caller: &str,
        sender: &PeerSender,
        from: Option<SocketAddr>,
        key: Option<KeyHash>,
    ) -> Result<Joined, ConnectError> {
        self.group.heard(caller, sender, from.map(|a| a.ip()));
        let joined = self.pin_caller(joined, caller, key).await;
        if is_member(&joined, caller) {
            return Ok(joined);
        }
        self.learn_caller(&joined, caller, sender, from, key)
            .await?;
        // The merge brought the caller's entry, with its name.
        Ok(self.group.service().group().joined.unwrap_or(joined))
    }

    /// A caller this satellite doesn't list as a member may be a newcomer
    /// whose Add hasn't reached it: fetch the caller's list once, at the
    /// address the call came from, on the peer port it named, pinned to the
    /// key the call came with, and merge it. The fetch is a `GetGroup`,
    /// which never starts one of its own, so two newcomers calling each
    /// other don't loop.
    async fn learn_caller(
        &self,
        joined: &Joined,
        caller: &str,
        sender: &PeerSender,
        from: Option<SocketAddr>,
        key: Option<KeyHash>,
    ) -> Result<(), ConnectError> {
        let port = u16::try_from(sender.peer_port).ok().filter(|p| *p != 0);
        if let (Some(from), Some(port), Some(key)) = (from, port, key) {
            let to = To::at(SocketAddr::new(from.ip().to_canonical(), port));
            let limit = self.group.limits().exchange;
            match self
                .group
                .get_group(&to, joined, caller, Some(key), limit)
                .await
            {
                Ok((list, seen)) => {
                    let pins = if unpinned(joined, caller) {
                        vec![(caller.to_owned(), seen)]
                    } else {
                        Vec::new()
                    };
                    if let Err(e) = self.group.merge(&joined.id, &list, &[], &pins).await {
                        tracing::info!("satellite group: merging the list of {caller}: {e}");
                    }
                }
                Err(e) => self
                    .group
                    .failed(caller, caller, "asking for the list of", &e),
            }
        }
        match self.group.service().group().joined {
            Some(now) if now.id == joined.id && is_member(&now, caller) => Ok(()),
            Some(now) if now.id == joined.id => Err(ConnectError::permission_denied(NOT_A_MEMBER)),
            _ => Err(ConnectError::failed_precondition(NOT_IN_THIS_GROUP)),
        }
    }
}

/// The routes, for the satellite's TLS listener (ADR 0041). Never on the
/// dashboard's listener, nor on the loopback API.
pub fn router(api: Arc<PeerApi>) -> Router {
    Router::new().add_service(api)
}

/// The key a call arrived with: the one its TLS handshake showed, which the
/// listener sets on the request (ADR 0041).
pub fn caller_key(ctx: &RequestContext) -> Option<KeyHash> {
    ctx.extensions().get::<PeerKey>().map(|key| key.0)
}

/// Refuses a call whose key isn't the one `mac`'s entry in `group` holds.
/// An entry without a key, and a call without one, pass: the key is pinned
/// by the call instead (ADR 0041). The refusal is unsigned, and never makes
/// the sender forget the group.
fn known_key(group: &Joined, mac: &str, key: Option<KeyHash>) -> Result<(), ConnectError> {
    let pinned = group
        .members
        .iter()
        .find(|m| same_mac(&m.mac, mac))
        .and_then(|m| m.key_hash);
    match (pinned, key) {
        (Some(pinned), Some(key)) if pinned == key => Ok(()),
        (Some(_), _) => Err(ConnectError::unauthenticated(format!(
            "This satellite doesn't know that key for {}.",
            name_in(group, mac)
        ))),
        (None, _) => Ok(()),
    }
}

/// The limits for the listener's PeerService routes.
pub fn limits() -> connectrpc::Limits {
    connectrpc::Limits::default()
        .with_max_request_body_size(MAX_BODY)
        .with_max_message_size(MAX_BODY)
}

/// The name `group`'s list has for the member `mac`, or its MAC.
fn name_in(group: &Joined, mac: &str) -> String {
    group
        .members
        .iter()
        .find(|m| same_mac(&m.mac, mac))
        .map(|m| m.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(mac)
        .to_owned()
}

/// `limit` to the nearest tenth of a second, as a result that ran out of
/// time says it.
fn tenths(limit: Duration) -> Duration {
    let tenths = (limit.as_millis() + 50) / 100;
    Duration::from_millis(u64::try_from(tenths * 100).unwrap_or(u64::MAX))
}

/// The sender's facts in a body; a body without them reads as Home
/// Assistant mode on port 0.
fn sender_of(field: Option<&PeerSender>) -> PeerSender {
    field.cloned().unwrap_or_default()
}

#[allow(refining_impl_trait)]
impl PeerService for PeerApi {
    async fn join(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerJoinRequest>,
    ) -> ServiceResult<PeerJoinResponse> {
        if !self.join_allowed() {
            return Err(ConnectError::failed_precondition(JOIN_CLOSED));
        }
        // The adding satellite's key is the one its handshake showed (ADR 0041).
        let adder_key =
            caller_key(&ctx).ok_or_else(|| ConnectError::unauthenticated(NO_KEY_SHOWN))?;
        // A satellite adding another one refuses to be added itself: two
        // that add each other at once both fail, and try again.
        let _joining = self.group.begin(Change::Joining).map_err(|busy| {
            ConnectError::unavailable(match busy {
                Change::Adding => ADDING,
                Change::Joining => JOINING,
            })
        })?;
        let request = request.to_owned_message();
        let key: [u8; KEY_LEN] = request
            .key
            .as_slice()
            .try_into()
            .map_err(|_| ConnectError::invalid_argument(BAD_KEY))?;
        let own_key = self.group.identity().map(|identity| identity.key_hash());
        let members = request
            .members
            .iter()
            .map(from_wire)
            .map(|mut member| {
                // The adder's entry holds the key it showed; this satellite's
                // entry holds its own (ADR 0041). The others' come from the list.
                if same_mac(&member.mac, &request.sender_mac) {
                    member.key_hash = Some(adder_key);
                } else if same_mac(&member.mac, self.group.own_mac()) {
                    member.key_hash = own_key.or(member.key_hash);
                }
                member
            })
            .collect();
        let group = Joined {
            id: request.group_id,
            key: Key::new(key),
            members,
        };
        let own = self
            .group
            .service()
            .join_group(group, self.group.own_mac(), &self.group.own_name())
            .await
            .map_err(crate::assistant_api::refused)?;
        // What the members refused before is of no group this one is in.
        self.group.reset_outside();
        Response::ok(PeerJoinResponse {
            member: MessageField::some(to_wire(&own)),
            ..Default::default()
        })
    }

    async fn get_group(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        // A valid tag is enough, even from a satellite this one doesn't
        // know: a removed member learns of its removal this way.
        let key = caller_key(&ctx);
        let (joined, hello): (_, PeerHello) = self.open(Rpc::GetGroup, parts, key)?;
        let from = ctx.peer_addr().map(|a| a.ip());
        self.group.heard(
            request.sender_mac,
            &sender_of(hello.sender.as_option()),
            from,
        );
        let joined = self.pin_caller(joined, request.sender_mac, key).await;
        let list = PeerMemberList {
            sender: MessageField::some(self.group.sender()),
            members: joined.members.iter().map(to_wire).collect(),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::GetGroup, &list))
    }

    async fn put_group(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, list): (_, PeerMemberList) = self.open(Rpc::PutGroup, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = &sender_of(list.sender.as_option());
        self.group
            .heard(&caller, sender, ctx.peer_addr().map(|a| a.ip()));
        let joined = self.pin_caller(joined, &caller, key).await;
        if !is_member(&joined, &caller) {
            self.learn_caller(&joined, &caller, sender, ctx.peer_addr(), key)
                .await?;
        }
        let members: Vec<_> = list.members.iter().map(from_wire).collect();
        match self.group.merge(&joined.id, &members, &[], &[]).await {
            Ok(_) => {}
            Err(Refusal::Conflict(_)) => {
                return Err(ConnectError::failed_precondition(NOT_IN_THIS_GROUP));
            }
            Err(other) => return Err(ConnectError::unavailable(other.sentence())),
        }
        let hello = PeerHello {
            sender: MessageField::some(self.group.sender()),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::PutGroup, &hello))
    }

    async fn get_notes(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, digest): (_, PeerNotesDigest) = self.open(Rpc::GetNotes, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = &sender_of(digest.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, sender, ctx.peer_addr(), key)
            .await?;
        let store = self.notes_store()?;
        let shared = store.shared();
        // Equal digests mean the member has what this satellite has: an
        // empty answer, with only the sender.
        let notes = if digest.digest == shared.digest() {
            PeerNotes {
                sender: MessageField::some(self.group.sender()),
                ..Default::default()
            }
        } else {
            shared.to_wire(self.group.sender())
        };
        Response::ok(self.answer(&joined, Rpc::GetNotes, &notes))
    }

    async fn put_notes(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, wire): (_, PeerNotes) = self.open(Rpc::PutNotes, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = &sender_of(wire.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, sender, ctx.peer_addr(), key)
            .await?;
        let store = self.notes_store()?;
        let from = name_in(&joined, &caller);
        match store.merge(Shared::from_wire(&wire)).await {
            Ok(changes) if !changes.is_empty() => tracing::info!(
                "satellite group: notes for everyone from {from}: {} new, {} changed, {} removed",
                changes.added.len(),
                changes.changed.len(),
                changes.removed.len()
            ),
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("satellite group: saving the notes for everyone from {from}: {e:#}");
                return Err(ConnectError::internal(
                    "This satellite couldn't save the notes for everyone. Try again.",
                ));
            }
        }
        let hello = PeerHello {
            sender: MessageField::some(self.group.sender()),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::PutNotes, &hello))
    }

    async fn deliver(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, message): (_, PeerMessage) = self.open(Rpc::Deliver, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = &sender_of(message.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, sender, ctx.peer_addr(), key)
            .await?;
        let from = name_in(&joined, &caller);
        let taken = self.take(&from, sender, &message.text).await;
        let (outcome, reason) = match taken {
            Taken::Played => (Outcome::OUTCOME_PLAYED, String::new()),
            Taken::Held => (Outcome::OUTCOME_HELD, String::new()),
            Taken::Refused(why) => {
                tracing::info!(
                    "satellite group: a message from {from}, {} characters, refused: {why}",
                    message.text.chars().count()
                );
                (Outcome::OUTCOME_REFUSED, why)
            }
        };
        let delivery = PeerDelivery {
            sender: MessageField::some(self.group.sender()),
            outcome: outcome.into(),
            reason,
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::Deliver, &delivery))
    }

    async fn call(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        // The call-back for a caller this satellite doesn't list counts
        // against the tool's limit, so the answer is still back inside the
        // caller's (ADR 0026).
        let started = Instant::now();
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, call): (_, PeerToolCall) = self.open(Rpc::Call, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = &sender_of(call.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, sender, ctx.peer_addr(), key)
            .await?;
        let from = name_in(&joined, &caller);
        let left = self.group.limits().run.saturating_sub(started.elapsed());
        let output = self
            .run(
                &from,
                sender,
                &call.tool,
                &call.arguments_json,
                tenths(left),
            )
            .await;
        let result = PeerToolResult {
            sender: MessageField::some(self.group.sender()),
            text: output.text,
            is_error: output.is_error,
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::Call, &result))
    }

    async fn monitor(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<ServiceStream<PeerEnvelope>> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, req): (_, PeerMonitorRequest) = self.open(Rpc::Monitor, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(req.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        let mode = match req.mode.as_known() {
            Some(BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS) => tap::Mode::Always,
            Some(BabyMonitorMode::BABY_MONITOR_MODE_ON_NOISE) => tap::Mode::OnNoise,
            _ => return Err(ConnectError::invalid_argument(BAD_MODE)),
        };
        let nonce: [u8; NONCE_LEN] = req
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| ConnectError::invalid_argument(BAD_NONCE))?;
        let monitor = self.baby_monitor()?.clone();
        let name = self.group.own_name();
        if let Some(why) = self.password_refusal(&sender) {
            return Err(ConnectError::failed_precondition(why));
        }
        if self.group.status().mode != Mode::Standalone {
            return Err(ConnectError::failed_precondition(format!(
                "{name} {HOME_ASSISTANT_MODE}"
            )));
        }
        let subscriber = match monitor.tap.subscribe(mode) {
            Ok(subscriber) => subscriber,
            Err(Refused::NotArmed) => {
                return Err(ConnectError::failed_precondition(format!(
                    "The baby monitor on {name} is off. Hold Action on it for 2 seconds."
                )));
            }
            Err(Refused::Full) => {
                return Err(ConnectError::failed_precondition(format!(
                    "{} satellites play {name} already.",
                    tap::MAX_LISTENERS
                )));
            }
        };
        let play = Play {
            group: self.group.clone(),
            from: name_in(&joined, &caller),
            joined,
            caller,
            nonce: nonce.to_vec(),
            stall: self.group.limits().stall,
        };
        let (tx, rx) = mpsc::channel(STREAM_CHANNEL);
        tokio::spawn(play.run(monitor, subscriber, tx));
        Response::ok(Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv()
                .await
                .map(|message| (Ok::<_, ConnectError>(message), rx))
        })))
    }

    async fn monitor_off(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, hello): (_, PeerHello) = self.open(Rpc::MonitorOff, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(hello.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        if let Some(why) = self.password_refusal(&sender) {
            return Err(ConnectError::failed_precondition(why));
        }
        let monitor = self.baby_monitor()?;
        let from = name_in(&joined, &caller);
        if monitor.turn_off() {
            tracing::info!("baby monitor: {from} turned this satellite's baby monitor off");
        } else {
            tracing::info!("baby monitor: {from} asked to turn off a baby monitor that is off");
        }
        let answer = PeerHello {
            sender: MessageField::some(self.group.sender()),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::MonitorOff, &answer))
    }

    async fn ring(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, ring): (_, PeerRing) = self.open(Rpc::Ring, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(ring.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        let id = call_id(&ring.call_id)?;
        let from = name_in(&joined, &caller);
        // The checks come in the order the owner can act on them; the Brain is
        // asked only when they all pass.
        let refused = match self.ring_refused(&sender, ring.sample_rate) {
            Some(refusal) => Some(refusal),
            None => self
                .ring_brain(&caller, &from, id, ring.everyone)
                .await
                .err(),
        };
        match refused {
            None => tracing::info!("call: {from} rang this satellite"),
            Some(refusal) => {
                tracing::info!(
                    "call: {from} rang this satellite, refused: {}",
                    refusal.words()
                );
            }
        }
        let answer = PeerRingResult {
            sender: MessageField::some(self.group.sender()),
            ringing: refused.is_none(),
            refusal: refused
                .map_or(
                    PeerCallRefusal::PEER_CALL_REFUSAL_UNSPECIFIED,
                    PeerCallRefusal::from,
                )
                .into(),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::Ring, &answer))
    }

    async fn pick_up(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, pick): (_, PeerPickUp) = self.open(Rpc::PickUp, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(pick.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        let id = call_id(&pick.call_id)?;
        let from = name_in(&joined, &caller);
        let connected = self.pick_up_brain(&caller, id).await;
        if connected {
            tracing::info!("call: {from} answered this satellite's call");
        } else {
            tracing::info!("call: {from} answered, but the call is gone");
        }
        let answer = PeerPickUpResult {
            sender: MessageField::some(self.group.sender()),
            connected,
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::PickUp, &answer))
    }

    async fn hang_up(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, hang): (_, PeerHangUp) = self.open(Rpc::HangUp, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(hang.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        let id = call_id(&hang.call_id)?;
        let reason = hang
            .reason
            .as_known()
            .map_or(EndReason::HungUp, EndReason::from);
        let from = name_in(&joined, &caller);
        tracing::info!("call: {from} ended the call: {}", end_words(reason));
        if let Some(brain) = &self.brain {
            let event = CallEvent::HangUp {
                mac: caller.clone(),
                id,
                reason,
            };
            if brain.try_send(Input::Call(event)).is_err() {
                tracing::warn!(
                    "call: the Brain didn't take {from}'s hang-up; the call ends on its own limits"
                );
            }
        }
        let answer = PeerHello {
            sender: MessageField::some(self.group.sender()),
            ..Default::default()
        };
        Response::ok(self.answer(&joined, Rpc::HangUp, &answer))
    }

    async fn call_audio(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<ServiceStream<PeerEnvelope>> {
        let parts = Parts {
            group_id: request.group_id,
            sender_mac: request.sender_mac,
            body: request.body,
            tag: request.tag,
        };
        let key = caller_key(&ctx);
        let (joined, req): (_, PeerCallAudioRequest) = self.open(Rpc::CallAudio, parts, key)?;
        let caller = request.sender_mac.to_owned();
        let sender = sender_of(req.sender.as_option());
        let joined = self
            .verified_member(joined, &caller, &sender, ctx.peer_addr(), key)
            .await?;
        let id = call_id(&req.call_id)?;
        let nonce: [u8; NONCE_LEN] = req
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| ConnectError::invalid_argument(BAD_NONCE))?;
        let calls = self.calls()?.clone();
        let name = self.group.own_name();
        let from = name_in(&joined, &caller);
        // Subscribed before the check, so no change of the call goes unseen.
        let serving = calls.serving();
        let now = serving.borrow().clone();
        if !serves(&now, id, &caller) {
            return Err(ConnectError::failed_precondition(format!(
                "{name} isn't in a call with {from}."
            )));
        }
        let play = CallPlay {
            group: self.group.clone(),
            joined,
            caller,
            from,
            id,
            nonce: nonce.to_vec(),
            stall: self.group.limits().stall,
            brain: self.brain.clone(),
        };
        let (tx, rx) = mpsc::channel(STREAM_CHANNEL);
        tokio::spawn(play.run(calls, serving, tx));
        Response::ok(Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv()
                .await
                .map(|message| (Ok::<_, ConnectError>(message), rx))
        })))
    }
}

impl PeerApi {
    /// Why the Brain can't take a ring from the sender (ADR 0037), before it
    /// is asked: a password the sender lacks, a mode, Calls off, another
    /// sample rate, and a Brain that is missing or nearly full. None when it
    /// may ring.
    fn ring_refused(&self, sender: &PeerSender, sample_rate: u32) -> Option<CallRefusal> {
        if self.password_refusal(sender).is_some() {
            return Some(CallRefusal::Password);
        }
        let status = self.group.status();
        if status.mode != Mode::Standalone {
            return Some(CallRefusal::Mode);
        }
        if !status.settings.calls() {
            return Some(CallRefusal::CallsOff);
        }
        if sample_rate != SAMPLE_RATE {
            return Some(CallRefusal::Unavailable);
        }
        match &self.brain {
            None => Some(CallRefusal::Unavailable),
            Some(brain) if brain.capacity() < BRAIN_RESERVE => Some(CallRefusal::Busy),
            Some(_) => None,
        }
    }

    /// The Brain's answer to a ring: it rings, or refuses. Busy when the
    /// Brain doesn't answer in time.
    async fn ring_brain(
        &self,
        mac: &str,
        from: &str,
        id: CallId,
        everyone: bool,
    ) -> Result<(), CallRefusal> {
        let Some(brain) = &self.brain else {
            return Err(CallRefusal::Unavailable);
        };
        let (reply, answered) = oneshot::channel();
        let event = CallEvent::Ring {
            from: Member {
                mac: mac.to_owned(),
                name: from.to_owned(),
            },
            id,
            everyone,
            reply,
        };
        match brain.try_send(Input::Call(event)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(CallRefusal::Busy),
            Err(TrySendError::Closed(_)) => return Err(CallRefusal::Unavailable),
        }
        match tokio::time::timeout(CALL_REPLY, answered).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) | Err(_) => Err(CallRefusal::Busy),
        }
    }

    /// Whether the Brain says the call `id` is connected: false when there is
    /// no Brain, its queue is full, or it doesn't answer in time.
    async fn pick_up_brain(&self, mac: &str, id: CallId) -> bool {
        let Some(brain) = &self.brain else {
            return false;
        };
        let (reply, answered) = oneshot::channel();
        let event = CallEvent::PickUp {
            mac: mac.to_owned(),
            id,
            reply,
        };
        if brain.try_send(Input::Call(event)).is_err() {
            return false;
        }
        matches!(
            tokio::time::timeout(CALL_REPLY, answered).await,
            Ok(Ok(true))
        )
    }
}

/// A call id as the wire carries it: 16 random bytes.
fn call_id(bytes: &[u8]) -> Result<CallId, ConnectError> {
    bytes
        .try_into()
        .map_err(|_| ConnectError::invalid_argument(BAD_CALL_ID))
}

/// Whether `serving` is the call `id` with the member `mac` (ADR 0037).
fn serves(serving: &Option<Serving>, id: CallId, mac: &str) -> bool {
    serving
        .as_ref()
        .is_some_and(|s| s.id == id && same_mac(&s.mac, mac))
}

/// How a call ended, for the log.
fn end_words(reason: EndReason) -> &'static str {
    match reason {
        EndReason::HungUp => "hung up",
        EndReason::Declined => "declined",
        EndReason::Unanswered => "nobody answered",
        EndReason::AnsweredElsewhere => "another member answered",
        EndReason::Muted => "its microphones are off",
        EndReason::NoSpeech => "nobody spoke",
        EndReason::TimeLimit => "the call reached its limit",
        EndReason::NoAudio => "no audio arrived",
        EndReason::CallsOff => "its Calls switch is off",
        EndReason::Restarting => "pinnad restarts",
        EndReason::Refused => "every member refused",
    }
}

/// One stream that plays this satellite's room to a member (ADR 0046).
struct Play {
    group: Arc<Group>,
    joined: Joined,
    /// The member that plays the room, by MAC.
    caller: String,
    /// The member's name in the group's list, for the log.
    from: String,
    /// The request's nonce, which every message carries.
    nonce: Vec<u8>,
    /// How long the member may take to read one message.
    stall: Duration,
}

impl Play {
    /// Runs the stream until it ends, sending `ended` when it can. The member
    /// is listed as playing the room while this runs (`played_by`), and the
    /// subscriber drops when it returns, which frees its place.
    async fn run(
        self,
        monitor: Arc<BabyMonitor>,
        mut subscriber: Subscriber,
        tx: mpsc::Sender<PeerEnvelope>,
    ) {
        let _playing = monitor.played_by(self.from.clone());
        let started = Instant::now();
        let mut seq = 0u64;
        let mut dropped = 0u64;
        let first = Event::Started(Box::new(PeerMonitorStarted {
            sample_rate: SAMPLE_RATE,
            ..Default::default()
        }));
        if !self.send(&tx, &mut seq, first).await {
            return;
        }
        let mut stopping = monitor.stopping_watch();
        let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
        // Err is the reason the stream ends with; Ok is the next message.
        let ended = loop {
            let next = tokio::select! {
                _ = stopping.wait_for(|stop| *stop) => {
                    Err(PeerMonitorEndReason::PEER_MONITOR_END_REASON_RESTARTING)
                }
                item = subscriber.recv() => match item {
                    None => Err(PeerMonitorEndReason::PEER_MONITOR_END_REASON_TURNED_OFF),
                    Some(Item::Audio(chunk)) => Ok(Event::Audio(pcm_bytes(&chunk))),
                    Some(Item::Gap { chunks }) => {
                        dropped += u64::from(chunks);
                        Ok(Event::Gap(chunks))
                    }
                },
                _ = beat.tick() => match self.ending() {
                    Some(reason) => Err(reason),
                    None => {
                        let now = Instant::now();
                        Ok(Event::Heartbeat(Box::new(PeerMonitorHeartbeat {
                            muted: monitor.tap.muted(now),
                            capture_ok: monitor.tap.capture_ok(now),
                            ..Default::default()
                        })))
                    }
                },
            };
            match next {
                Ok(event) => {
                    if !self.send(&tx, &mut seq, event).await {
                        break None;
                    }
                }
                Err(reason) => break Some(reason),
            }
        };
        if let Some(reason) = ended {
            self.send(
                &tx,
                &mut seq,
                Event::Ended(Box::new(PeerMonitorEnd {
                    reason: reason.into(),
                    ..Default::default()
                })),
            )
            .await;
        }
        tracing::info!(
            "baby monitor: {} played this satellite's room for {}s, {dropped} chunks dropped, ended: {}",
            self.from,
            started.elapsed().as_secs(),
            ended.map_or("the member stopped reading", reason_name),
        );
    }

    /// Why the stream has to end, as a heartbeat finds it: the group is off
    /// here, this satellite left standalone mode, or the member was removed.
    fn ending(&self) -> Option<PeerMonitorEndReason> {
        let saved = self.group.service().group();
        if !saved.on {
            return Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_GROUP_OFF);
        }
        if self.group.status().mode != Mode::Standalone {
            return Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_MODE);
        }
        match saved.joined {
            Some(joined) if is_member(&joined, &self.caller) => None,
            Some(_) => Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_REMOVED),
            None => Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_GROUP_OFF),
        }
    }

    /// Seals `event` as the stream's next message and hands it to the
    /// member. False once the member is gone, or hasn't taken the message
    /// within the stall limit: the stream stops then, and frees its place.
    async fn send(&self, tx: &mpsc::Sender<PeerEnvelope>, seq: &mut u64, event: Event) -> bool {
        let body = PeerMonitorMessage {
            sender: MessageField::some(self.group.sender()),
            nonce: self.nonce.clone(),
            seq: *seq,
            event: Some(event),
            ..Default::default()
        };
        *seq += 1;
        let sealed = envelope::seal(
            &self.joined,
            self.group.own_mac(),
            Rpc::Monitor.answer(),
            &body,
        );
        match tokio::time::timeout(self.stall, tx.send(sealed)).await {
            Ok(Ok(())) => true,
            Ok(Err(_)) => false,
            Err(_) => {
                tracing::info!(
                    "baby monitor: {} didn't read a message for {}s",
                    self.from,
                    self.stall.as_secs()
                );
                false
            }
        }
    }
}

/// One stream that carries this satellite's microphone to the member in a
/// call (ADR 0037): silence until the Brain opens the microphone, then the
/// tap's frames, each as an envelope with the request's nonce and a number.
struct CallPlay {
    group: Arc<Group>,
    joined: Joined,
    /// The member in the call, by MAC.
    caller: String,
    /// The member's name in the group's list, for the log.
    from: String,
    id: CallId,
    /// The request's nonce, which every message carries.
    nonce: Vec<u8>,
    /// How long the member may take to read one message.
    stall: Duration,
    /// The Brain's queue, for the speech this side hears.
    brain: Option<mpsc::Sender<Input>>,
}

/// What a call's stream does next.
enum Step {
    /// Go on with the next frame.
    Next,
    /// The Brain stopped serving the call: the stream says it ended.
    Ended,
    /// The member stopped reading, or the stream is gone.
    Gone,
}

impl CallPlay {
    /// Runs the stream until the call ends. The tap is subscribed only while
    /// the Brain says the microphone is open, so nothing from before is sent.
    async fn run(
        self,
        calls: Arc<Calls>,
        mut serving: watch::Receiver<Option<Serving>>,
        tx: mpsc::Sender<PeerEnvelope>,
    ) {
        let started = Instant::now();
        let mut seq = 0u64;
        let mut chunks = 0u64;
        let mut gaps = 0u64;
        let mut dropped = 0u64;
        let mut vad = Vad::new();
        let mut speech_said: Option<Instant> = None;
        let mut subscriber: Option<CallSubscriber> = None;
        let mut silence = tokio::time::interval(FRAME);
        silence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut ended = false;
        loop {
            let now = serving.borrow_and_update().clone();
            if !self.follow(&calls, &now, &mut subscriber) {
                ended = true;
                break;
            }
            let step = tokio::select! {
                changed = serving.changed() => match changed {
                    Ok(()) => Step::Next,
                    Err(_) => Step::Ended,
                },
                _ = silence.tick(), if subscriber.is_none() => {
                    let frame = [0i16; FRAME_SAMPLES];
                    self.send(&tx, &mut seq, CallAudioEvent::Audio(pcm_bytes(&frame))).await
                }
                item = next_frame(&mut subscriber), if subscriber.is_some() => match item {
                    Some(CallItem::Audio(frame)) => {
                        chunks += 1;
                        let speech = vad.process(&frame);
                        if speech && self.speech_due(&mut speech_said) {
                            self.heard_speech();
                        }
                        self.send(&tx, &mut seq, CallAudioEvent::Audio(pcm_bytes(&frame))).await
                    }
                    Some(CallItem::Gap(n)) => {
                        gaps += 1;
                        dropped += u64::from(n);
                        calls.dropped_sending(u64::from(n));
                        self.send(&tx, &mut seq, CallAudioEvent::Gap(n)).await
                    }
                    // Another subscriber took the tap: silence until the Brain
                    // opens the microphone again.
                    None => {
                        subscriber = None;
                        Step::Next
                    }
                },
            };
            match step {
                Step::Next => {}
                Step::Ended => {
                    ended = true;
                    break;
                }
                Step::Gone => break,
            }
        }
        if ended {
            let reason = PeerCallEndReason::PEER_CALL_END_REASON_HUNG_UP;
            self.send(&tx, &mut seq, CallAudioEvent::Ended(reason.into()))
                .await;
        }
        tracing::info!(
            "call: {} heard this satellite's microphone for {}s, {chunks} chunks sent, {gaps} gaps, {dropped} chunks dropped",
            self.from,
            started.elapsed().as_secs(),
        );
    }

    /// Whether the call still runs as `serving` says, and the tap is
    /// subscribed exactly while the Brain opens the microphone.
    fn follow(
        &self,
        calls: &Calls,
        serving: &Option<Serving>,
        subscriber: &mut Option<CallSubscriber>,
    ) -> bool {
        if !serves(serving, self.id, &self.caller) {
            return false;
        }
        let open = serving.as_ref().is_some_and(|s| s.mic_open);
        match (open, subscriber.is_some()) {
            (true, false) => *subscriber = Some(calls.tap.subscribe()),
            (false, true) => *subscriber = None,
            _ => {}
        }
        true
    }

    /// Whether a speech note is due: at most one a second (ADR 0037).
    fn speech_due(&self, said: &mut Option<Instant>) -> bool {
        if said.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            *said = Some(Instant::now());
            true
        } else {
            false
        }
    }

    /// Tells the Brain that the microphone here carries speech. Never waits
    /// for the Brain's queue.
    fn heard_speech(&self) {
        if let Some(brain) = &self.brain {
            let event = CallEvent::Media {
                id: self.id,
                note: MediaNote::SpeechHere,
            };
            let _ = brain.try_send(Input::Call(event));
        }
    }

    /// Seals `event` as the stream's next message and hands it to the
    /// member. `Gone` once the member is gone, or hasn't taken the message
    /// within the stall limit.
    async fn send(
        &self,
        tx: &mpsc::Sender<PeerEnvelope>,
        seq: &mut u64,
        event: CallAudioEvent,
    ) -> Step {
        let body = PeerCallAudioMessage {
            sender: MessageField::some(self.group.sender()),
            nonce: self.nonce.clone(),
            seq: *seq,
            event: Some(event),
            ..Default::default()
        };
        *seq += 1;
        let sealed = envelope::seal(
            &self.joined,
            self.group.own_mac(),
            Rpc::CallAudio.answer(),
            &body,
        );
        match tokio::time::timeout(self.stall, tx.send(sealed)).await {
            Ok(Ok(())) => Step::Next,
            Ok(Err(_)) => Step::Gone,
            Err(_) => {
                tracing::info!(
                    "call: {} didn't read the audio for {}s",
                    self.from,
                    self.stall.as_secs()
                );
                Step::Gone
            }
        }
    }
}

/// The next frame of the microphone's tap, or pending while there is no
/// subscriber. `None` once the subscriber was replaced.
async fn next_frame(subscriber: &mut Option<CallSubscriber>) -> Option<CallItem> {
    match subscriber {
        Some(subscriber) => subscriber.recv().await,
        None => std::future::pending().await,
    }
}

/// The reason a stream ended with, for the log.
fn reason_name(reason: PeerMonitorEndReason) -> &'static str {
    match reason {
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_TURNED_OFF => "turned off",
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_RESTARTING => "pinnad restarts",
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_REMOVED => "the member was removed",
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_GROUP_OFF => "satellite group is off",
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_MODE => "standalone mode ended",
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_UNSPECIFIED => "unspecified",
    }
}

/// The audio as a stream carries it: signed 16-bit little-endian samples.
fn pcm_bytes(chunk: &[i16]) -> Vec<u8> {
    chunk.iter().flat_map(|s| s.to_le_bytes()).collect()
}
