//! The satellite group at run time (ADR 0026): what this satellite knows of
//! the other members that is never saved (each one's mode, when it was last
//! seen, where it called from), the client that calls them, and the changes
//! the dashboard makes that other members must hear of: Add, Remove, and
//! switching the group off.
//!
//! The saved group belongs to the standalone service. Each change here calls
//! the other satellite first and commits after, never while a commit runs.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use buffa::MessageField;
use connectrpc::ConnectError;
use futures::future::join_all;
use pinna_api::{
    BabyMonitorMode, PeerCallAudioRequest, PeerCallEndReason, PeerDelivery, PeerHangUp, PeerHello,
    PeerJoinRequest, PeerMember, PeerMemberList, PeerMessage, PeerMonitorMessage,
    PeerMonitorRequest, PeerNotes, PeerNotesDigest, PeerPickUp, PeerPickUpResult, PeerRing,
    PeerRingResult, PeerSender, PeerToolCall, PeerToolResult,
};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::sync::watch;

use super::client::{CallAudio, Client, Failed, Monitor, To};
use super::envelope::Rpc;
use super::model::{self, Member, mac_form, same_mac};
use super::notes::{NotesStore, Shared};
use super::peer::SAMPLE_RATE;
use super::persisted::Joined;
use super::tls::{Identity, KeyHash};
use super::view::CandidateState;
use crate::call::CallId;
use crate::monitor::BabyMonitor;
use crate::satellites::{Found, Seen, mac_digits};
use crate::settings::Mode;
use crate::standalone::service::group::{
    IN_A_GROUP_THERE, Merging, OFF_HERE, OFF_THERE, next_version,
};
use crate::standalone::service::{Refusal, Service};
use crate::voice::Snapshot;

const ADDING_HERE: &str = "This satellite is adding or joining another one. Try again in a moment.";
const NOT_FOUND: &str =
    "The search doesn't list that satellite now. Reload the page, then try again.";
const MEMBER_ALREADY: &str = "That satellite is in this group already.";
const UNREACHABLE: &str = "The satellite being added didn't answer. Check that it is on and on \
     the same network, then try again.";
const BUSY_THERE: &str =
    "The satellite being added is adding or joining another one. Try again in a moment.";
const NO_RANDOM: &str = "This satellite couldn't draw a key for the group. Try again.";
const REMOVE_ITSELF: &str =
    "To take this satellite out of the group, switch Satellite group off here.";
const UPDATE_THERE: &str = "Update Pinna there. It can't join a group until it runs this version.";
const STOPPING: &str = "pinnad is shutting down. Try again once it runs.";
const NO_NONCE: &str = "This satellite couldn't draw a random number for the stream. Try again.";
const NO_KEY: &str =
    "This satellite has no TLS key yet. Switch Satellite group off and on, then try again.";

/// Every time limit of the calls between members, so tests can pass
/// milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For each address the search heard to accept a connection: the first
    /// IPv4 address, then the first IPv6 address.
    pub connect: Duration,
    /// A call someone waits on: a tool call ends inside the brain's tool
    /// limit of 10 s (ADR 0017), and an Add inside the dashboard's patience.
    pub call: Duration,
    /// A call nobody waits on: the minute's exchange, the call-back for an
    /// unknown caller, and telling the members of a change.
    pub exchange: Duration,
    /// How long a member that is sent a message waits for its own Brain to
    /// take it, well inside the caller's limit: the Brain answers at once
    /// unless its queue is stuck.
    pub deliver: Duration,
    /// How long a member takes, from a call's arrival, to run a tool
    /// another member asked for, so its answer is back inside the caller's
    /// limit: the call-back for a caller it doesn't list counts too. `/mcp`
    /// has no limit of its own.
    pub run: Duration,
    /// How long a baby monitor's stream waits for a listener to take one
    /// message (ADR 0046). A listener that doesn't read for this long loses
    /// its place.
    pub stall: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(1),
            call: Duration::from_millis(9500),
            exchange: Duration::from_secs(5),
            deliver: Duration::from_secs(2),
            run: Duration::from_secs(7),
            stall: Duration::from_secs(10),
        }
    }
}

/// What this satellite heard last from one other satellite of the group.
/// Kept in memory only: none of it is worth a write to flash every minute.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Peer {
    /// From its last signed call or answer.
    pub mode: Option<Mode>,
    /// Whether it has a dashboard password, from its last signed call or
    /// answer (ADR 0029). A sender that leaves the fact out counts as without.
    pub has_password: Option<bool>,
    /// Whether it has *Answer once in the group* on, from its last signed call
    /// or answer (ADR 0026). Off until one says otherwise.
    pub answer_once: bool,
    /// Whether it has *Share notes in the group* on, from its last signed
    /// call or answer (ADR 0043). Off until one says otherwise.
    pub share_notes: bool,
    /// Whether its baby monitor is on (ADR 0046), from its last signed call
    /// or answer. Off until one says otherwise.
    pub baby_monitor: bool,
    /// When it last answered the search, a call, or called.
    pub last_seen: Option<SystemTime>,
    /// Searches in a row that listed it outside this group while it refused
    /// a `GetGroup` as not in this group.
    pub outside: u32,
    /// Where its last signed call came from, and the dashboard port it named.
    /// Nothing reads them: messages and tool calls go to the addresses the
    /// search heard, and a member it no longer lists isn't called
    /// (ADR 0026).
    pub address: Option<IpAddr>,
    pub web_port: Option<u16>,
    /// A call to it failed and that was logged: the next failure isn't,
    /// until it answers again. The exchange calls it every minute.
    failure_logged: bool,
}

/// A change to the group that calls another satellite. One at a time: a
/// satellite adding another refuses to be added itself (ADR 0026).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Adding,
    Joining,
}

/// Holds [`Change`] until dropped.
pub struct Changing<'a>(&'a Group);

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        *self.0.change.lock().unwrap() = None;
    }
}

/// The satellite group's handle, shared by the dashboard's API, the
/// `PeerService` server and the minute's exchange.
pub struct Group {
    service: Arc<Service>,
    /// In lowercase colon form.
    own_mac: String,
    /// This satellite's dashboard port, which every signed call names.
    web_port: u16,
    /// The port its PeerService listens on (ADR 0041), which every call names.
    peer_port: u16,
    status: watch::Receiver<Snapshot>,
    satellites: watch::Receiver<Seen>,
    client: Client,
    limits: Limits,
    /// By MAC digits.
    peers: Mutex<HashMap<String, Peer>>,
    change: Mutex<Option<Change>>,
    /// The notes for everyone (ADR 0043). Set once, before the group runs;
    /// `None` until then, and the group takes no notes.
    notes: OnceLock<Arc<dyn NotesStore>>,
    /// This satellite's baby monitor (ADR 0046), set once like the notes:
    /// its facts are in every signed call, and `None` until then.
    baby_monitor: OnceLock<Arc<BabyMonitor>>,
}

impl Group {
    pub fn new(
        service: Arc<Service>,
        own_mac: &str,
        web_port: u16,
        peer_port: u16,
        status: watch::Receiver<Snapshot>,
        satellites: watch::Receiver<Seen>,
        limits: Limits,
    ) -> Self {
        Self {
            service,
            own_mac: mac_form(own_mac),
            web_port,
            peer_port,
            status,
            satellites,
            client: Client::new(limits.connect),
            limits,
            peers: Mutex::new(HashMap::new()),
            change: Mutex::new(None),
            notes: OnceLock::new(),
            baby_monitor: OnceLock::new(),
        }
    }

    pub fn service(&self) -> &Service {
        &self.service
    }

    /// Sets the store of the notes for everyone (ADR 0043).
    pub fn set_notes(&self, store: Arc<dyn NotesStore>) {
        if self.notes.set(store).is_err() {
            tracing::warn!("satellite group: the notes store was set already");
        }
    }

    /// The store of the notes for everyone, once one is set.
    pub fn notes(&self) -> Option<Arc<dyn NotesStore>> {
        self.notes.get().cloned()
    }

    /// Sets this satellite's baby monitor (ADR 0046), once.
    pub fn set_baby_monitor(&self, monitor: Arc<BabyMonitor>) {
        if self.baby_monitor.set(monitor).is_err() {
            tracing::warn!("satellite group: the baby monitor was set already");
        }
    }

    /// This satellite's baby monitor, once one is set.
    pub fn baby_monitor(&self) -> Option<Arc<BabyMonitor>> {
        self.baby_monitor.get().cloned()
    }

    /// Whether this satellite is in a group and shares the notes for everyone
    /// (ADR 0043).
    pub fn shares_notes(&self) -> bool {
        let group = self.service.group();
        group.joined.is_some() && group.share_notes
    }

    pub fn own_mac(&self) -> &str {
        &self.own_mac
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// This satellite's TLS key (ADR 0041), once the switch has made it.
    pub fn identity(&self) -> Option<Identity> {
        self.service.group().tls
    }

    /// The key a call to the member `mac` of `group` is pinned to: the one
    /// its entry holds. `None` for an entry without one, which is only ever
    /// asked for its list.
    pub fn key_of(group: &Joined, mac: &str) -> Option<KeyHash> {
        group
            .members
            .iter()
            .find(|m| same_mac(&m.mac, mac))
            .and_then(|m| m.key_hash)
    }

    /// This satellite's friendly name now.
    pub fn own_name(&self) -> String {
        self.status.borrow().friendly_name.clone()
    }

    /// What the Brain published last. Never held across an await.
    pub fn status(&self) -> watch::Ref<'_, Snapshot> {
        self.status.borrow()
    }

    /// This satellite's facts, which every signed call and answer carries.
    pub fn sender(&self) -> PeerSender {
        PeerSender {
            web_port: self.web_port.into(),
            peer_port: self.peer_port.into(),
            mode: crate::api::api_mode(self.status.borrow().mode).into(),
            has_password: crate::auth::has_password(&self.service.dashboard()),
            answer_once: self.service.group().answer_once,
            share_notes: self.service.group().share_notes,
            baby_monitor: self.baby_monitor().is_some_and(|m| m.is_on()),
            ..Default::default()
        }
    }

    /// What the search found last.
    pub fn seen(&self) -> Seen {
        self.satellites.borrow().clone()
    }

    /// The search's results as they come.
    pub fn satellites(&self) -> watch::Receiver<Seen> {
        self.satellites.clone()
    }

    /// Start a change, unless another one runs; then that one is returned.
    pub fn begin(&self, change: Change) -> Result<Changing<'_>, Change> {
        let mut current = self.change.lock().unwrap();
        if let Some(busy) = *current {
            return Err(busy);
        }
        *current = Some(change);
        Ok(Changing(self))
    }

    /// What this satellite heard last from the satellite with `mac`.
    pub fn peer(&self, mac: &str) -> Option<Peer> {
        self.peers.lock().unwrap().get(&mac_digits(mac)).cloned()
    }

    fn with_peer<T>(&self, mac: &str, f: impl FnOnce(&mut Peer) -> T) -> T {
        let mut peers = self.peers.lock().unwrap();
        f(peers.entry(mac_digits(mac)).or_default())
    }

    /// A signed call or answer from `mac` verified: keep its facts, and,
    /// for a call, where it came from.
    pub fn heard(&self, mac: &str, sender: &PeerSender, address: Option<IpAddr>) {
        let mode = match sender.mode.as_known() {
            Some(pinna_api::Mode::MODE_STANDALONE) => Mode::Standalone,
            _ => Mode::HomeAssistant,
        };
        self.with_peer(mac, |peer| {
            peer.mode = Some(mode);
            peer.has_password = Some(sender.has_password);
            peer.answer_once = sender.answer_once;
            peer.share_notes = sender.share_notes;
            peer.baby_monitor = sender.baby_monitor;
            peer.last_seen = Some(SystemTime::now());
            peer.failure_logged = false;
            // Signed with the key: it is in this group.
            peer.outside = 0;
            if let Some(address) = address {
                peer.address = Some(address.to_canonical());
                peer.web_port = u16::try_from(sender.web_port).ok().filter(|p| *p != 0);
            }
        });
    }

    /// Whether the satellite with `mac` can claim the wake word for this
    /// group (ADR 0026): a member the search lists, with *Answer once in the
    /// group* on as its last signed call or answer said. The one place that
    /// decides it, so a rule for who can claim is added here only.
    pub fn can_claim(&self, mac: &str) -> bool {
        // Only a member whose record names its peer port can send a claim: an
        // older Pinna sends none (ADR 0041).
        let listed = self
            .seen()
            .by_mac(mac)
            .is_some_and(|found| found.peer_port.is_some());
        listed && self.peer(mac).is_some_and(|peer| peer.answer_once)
    }

    /// Whether this satellite arbitrates the wake word: in a group, with
    /// *Answer once in the group* on.
    pub fn arbitrating(&self) -> bool {
        let group = self.service.group();
        group.on && group.answer_once && group.joined.is_some()
    }

    /// Whether another member could send a claim now, so a detection waits
    /// for it (ADR 0026).
    pub fn claimers(&self) -> bool {
        self.other_members()
            .iter()
            .any(|(m, _)| self.can_claim(&m.mac))
    }

    /// The claim addresses of the members that can claim: the first IPv4
    /// address the search heard, then the first IPv6 one, on `port`.
    pub fn claim_targets(&self, port: u16) -> Vec<SocketAddr> {
        let seen = self.seen();
        self.other_members()
            .iter()
            .filter(|(m, _)| self.can_claim(&m.mac))
            .filter_map(|(m, _)| seen.by_mac(&m.mac))
            .flat_map(|found| {
                let v4 = found
                    .ipv4
                    .first()
                    .map(|ip| SocketAddr::new(IpAddr::V4(*ip), port));
                let v6 = found
                    .ipv6
                    .first()
                    .map(|ip| SocketAddr::new(IpAddr::V6(*ip), port));
                v4.into_iter().chain(v6)
            })
            .collect()
    }

    /// The name a member answers to: the search's friendly name, else the
    /// last name the list kept, for a log line and the Overview.
    pub fn member_name(&self, mac: &str) -> String {
        if let Some(found) = self.seen().by_mac(mac) {
            return found.friendly_name.clone();
        }
        self.service
            .group()
            .joined
            .map_or_else(|| mac.to_owned(), |joined| name_of(&joined, mac))
    }

    /// The search heard `mac` just now.
    pub fn seen_by_search(&self, mac: &str) {
        self.with_peer(mac, |peer| peer.last_seen = Some(SystemTime::now()));
    }

    /// Count one more search that found `mac` outside the group, or end its
    /// count. Returns the count.
    pub fn outside(&self, mac: &str, outside: bool) -> u32 {
        self.with_peer(mac, |peer| {
            peer.outside = if outside { peer.outside + 1 } else { 0 };
            peer.outside
        })
    }

    /// Whether the member with `mac` refused a `GetGroup` as not in this
    /// group after the latest search listed it outside the group. Only then
    /// does the page offer it as a satellite that left: its record alone
    /// may be older than its Add.
    pub fn answered_outside(&self, mac: &str) -> bool {
        self.peer(mac).is_some_and(|peer| peer.outside > 0)
    }

    /// Merge another member's lists and the names the search heard into the
    /// saved group (see [`Service::exchange_members`]). A member whose entry
    /// the merge raised and that isn't removed was added back somewhere
    /// else: its count of searches outside the group ends, since the search
    /// may still hold its record from before.
    pub async fn merge(
        &self,
        id: &str,
        remote: &[Member],
        heard: &[(String, String)],
        pins: &[(String, KeyHash)],
    ) -> Result<Merging, Refusal> {
        let before = self.service.group().joined.filter(|j| j.id == id);
        // Whether the merge takes this satellite out, rather than leaving it
        // the last member: only then does it drop the others' notes (ADR
        // 0043). The last member keeps them, so replacing the other
        // satellite of a pair loses no notes.
        let removed_here = before.as_ref().is_some_and(|b| {
            model::own_removed(&model::merge(&b.members, remote).members, &self.own_mac)
        });
        let merging = self
            .service
            .exchange_members(id, remote, heard, pins, &self.own_mac)
            .await?;
        if merging == Merging::Forgot && removed_here {
            self.drop_foreign_notes().await;
        }
        if merging == Merging::Saved
            && let Some(now) = self.service.group().joined.filter(|j| j.id == id)
        {
            let version = |mac: &str| {
                before.as_ref().and_then(|b| {
                    b.members
                        .iter()
                        .find(|m| same_mac(&m.mac, mac))
                        .map(|m| m.version)
                })
            };
            for member in now.members.iter().filter(|m| !m.removed) {
                if version(&member.mac).is_none_or(|v| v < member.version) {
                    self.outside(&member.mac, false);
                }
            }
        }
        Ok(merging)
    }

    /// Forget every count of searches outside the group: what happened
    /// between them isn't known.
    pub fn reset_outside(&self) {
        for peer in self.peers.lock().unwrap().values_mut() {
            peer.outside = 0;
        }
    }

    /// Log a call to `name` that brought nothing, once until it answers
    /// again: the exchange may fail the same way every minute.
    pub fn failed(&self, mac: &str, name: &str, what: &str, failed: &Failed) {
        let first = self.with_peer(mac, |peer| {
            !std::mem::replace(&mut peer.failure_logged, true)
        });
        match failed {
            Failed::BadAnswer if first => {
                tracing::warn!("satellite group: {what} {name}: {failed}");
            }
            _ if first => tracing::info!("satellite group: {what} {name}: {failed}"),
            _ => tracing::debug!("satellite group: {what} {name}: {failed}"),
        }
    }

    /// The member list of `group` as the member `peer_mac` at `to` has it,
    /// and the key it showed. `expect` pins the connection (ADR 0041); without
    /// it, the key is learnt from the answer.
    pub async fn get_group(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        expect: Option<KeyHash>,
        deadline: Duration,
    ) -> Result<(Vec<Member>, KeyHash), Failed> {
        let hello = PeerHello {
            sender: MessageField::some(self.sender()),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (list, key): (PeerMemberList, KeyHash) = self
            .client
            .signed(
                to,
                &identity,
                expect,
                Rpc::GetGroup,
                group,
                &self.own_mac,
                peer_mac,
                &hello,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            list.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok((list.members.iter().map(from_wire).collect(), key))
    }

    /// This satellite's TLS key for a call to `peer_mac`. Without one, no
    /// call can be made.
    fn identity_for(&self, peer_mac: &str) -> Result<Identity, Failed> {
        self.identity().ok_or_else(|| {
            Failed::Unreachable(connectrpc::ConnectError::failed_precondition(format!(
                "no TLS key to call {peer_mac} with"
            )))
        })
    }

    /// Hand `group`'s member list to the member `peer_mac` at `to`.
    pub async fn put_group(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        deadline: Duration,
    ) -> Result<(), Failed> {
        let list = PeerMemberList {
            sender: MessageField::some(self.sender()),
            members: group.members.iter().map(to_wire).collect(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (hello, _): (PeerHello, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::PutGroup,
                group,
                &self.own_mac,
                peer_mac,
                &list,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            hello.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(())
    }

    /// The notes for everyone of the member `peer_mac` at `to`, as its answer
    /// to this satellite's digest: nothing when the digests match (ADR 0043).
    /// Without a store, this satellite's digest is the one of no notes.
    pub async fn get_notes(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        deadline: Duration,
    ) -> Result<Shared, Failed> {
        let own = self.notes().map(|store| store.shared()).unwrap_or_default();
        let digest = PeerNotesDigest {
            sender: MessageField::some(self.sender()),
            digest: own.digest().to_vec(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (notes, _): (PeerNotes, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::GetNotes,
                group,
                &self.own_mac,
                peer_mac,
                &digest,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            notes.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(Shared::from_wire(&notes))
    }

    /// Hand the notes for everyone that changed, `notes`, to the member
    /// `peer_mac` at `to` (ADR 0043).
    pub async fn put_notes(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        notes: &Shared,
        deadline: Duration,
    ) -> Result<(), Failed> {
        let body = notes.to_wire(self.sender());
        let identity = self.identity_for(peer_mac)?;
        let (hello, _): (PeerHello, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::PutNotes,
                group,
                &self.own_mac,
                peer_mac,
                &body,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            hello.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(())
    }

    /// Turn off the baby monitor of the member `peer_mac` at `to`. Its signed
    /// answer is its own facts, which say it is off (ADR 0046).
    pub async fn monitor_off(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        deadline: Duration,
    ) -> Result<(), Failed> {
        let hello = PeerHello {
            sender: MessageField::some(self.sender()),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (answer, _): (PeerHello, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::MonitorOff,
                group,
                &self.own_mac,
                peer_mac,
                &hello,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            answer.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(())
    }

    /// Open the stream that plays the room of the member `peer_mac` at `to`
    /// in `mode` (ADR 0046). The request has a nonce of its own, and the
    /// call returns once the member has accepted it with `started`, within
    /// `deadline`.
    pub async fn monitor(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        mode: BabyMonitorMode,
        deadline: Duration,
    ) -> Result<(Monitor, PeerMonitorMessage), Failed> {
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Failed::Unreachable(ConnectError::internal(NO_NONCE)))?;
        let request = PeerMonitorRequest {
            sender: MessageField::some(self.sender()),
            mode: mode.into(),
            nonce: nonce.to_vec(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        self.client
            .monitor(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                group,
                &self.own_mac,
                peer_mac,
                &request,
                deadline,
            )
            .await
    }

    /// Hand `text` to the member `peer_mac` at `to`, to say. Its signed
    /// answer says whether it plays now, is held or is refused.
    pub async fn deliver(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        text: &str,
        deadline: Duration,
    ) -> Result<PeerDelivery, Failed> {
        let message = PeerMessage {
            sender: MessageField::some(self.sender()),
            text: text.to_owned(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (delivery, _): (PeerDelivery, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::Deliver,
                group,
                &self.own_mac,
                peer_mac,
                &message,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            delivery
                .sender
                .as_option()
                .unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(delivery)
    }

    /// Have the member `peer_mac` at `to` run the device tool `tool` with
    /// `arguments`, a JSON object, as its `/mcp` would. Its signed answer is
    /// the tool's result.
    pub async fn call(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        tool: &str,
        arguments: &str,
        deadline: Duration,
    ) -> Result<PeerToolResult, Failed> {
        let call = PeerToolCall {
            sender: MessageField::some(self.sender()),
            tool: tool.to_owned(),
            arguments_json: arguments.to_owned(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (result, _): (PeerToolResult, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::Call,
                group,
                &self.own_mac,
                peer_mac,
                &call,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            result.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(result)
    }

    /// Ring the member `peer_mac` at `to` for call `id` (ADR 0037). Its
    /// signed answer is ringing, or the reason it refused.
    pub async fn ring(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        id: CallId,
        everyone: bool,
        deadline: Duration,
    ) -> Result<PeerRingResult, Failed> {
        let ring = PeerRing {
            sender: MessageField::some(self.sender()),
            call_id: id.to_vec(),
            everyone,
            sample_rate: SAMPLE_RATE,
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (answer, _): (PeerRingResult, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::Ring,
                group,
                &self.own_mac,
                peer_mac,
                &ring,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            answer.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(answer)
    }

    /// Tell the member `peer_mac` at `to` that someone answered its call `id`.
    /// Its signed answer says whether the call is connected.
    pub async fn pick_up(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        id: CallId,
        deadline: Duration,
    ) -> Result<PeerPickUpResult, Failed> {
        let pick_up = PeerPickUp {
            sender: MessageField::some(self.sender()),
            call_id: id.to_vec(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (answer, _): (PeerPickUpResult, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::PickUp,
                group,
                &self.own_mac,
                peer_mac,
                &pick_up,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            answer.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(answer)
    }

    /// Tell the member `peer_mac` at `to` that call `id` ends, and why. Its
    /// signed answer is its own facts.
    pub async fn hang_up(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        id: CallId,
        reason: PeerCallEndReason,
        deadline: Duration,
    ) -> Result<(), Failed> {
        let hang_up = PeerHangUp {
            sender: MessageField::some(self.sender()),
            call_id: id.to_vec(),
            reason: reason.into(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        let (answer, _): (PeerHello, _) = self
            .client
            .signed(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                Rpc::HangUp,
                group,
                &self.own_mac,
                peer_mac,
                &hang_up,
                deadline,
            )
            .await?;
        self.heard(
            peer_mac,
            answer.sender.as_option().unwrap_or(&PeerSender::default()),
            None,
        );
        Ok(())
    }

    /// Open the stream of the member `peer_mac`'s microphone at `to` in call
    /// `id` (ADR 0037). The request has a nonce of its own.
    pub async fn call_audio(
        &self,
        to: &To,
        group: &Joined,
        peer_mac: &str,
        id: CallId,
        deadline: Duration,
    ) -> Result<CallAudio, Failed> {
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Failed::Unreachable(ConnectError::internal(NO_NONCE)))?;
        let request = PeerCallAudioRequest {
            sender: MessageField::some(self.sender()),
            call_id: id.to_vec(),
            nonce: nonce.to_vec(),
            ..Default::default()
        };
        let identity = self.identity_for(peer_mac)?;
        self.client
            .call_audio(
                to,
                &identity,
                Self::key_of(group, peer_mac),
                group,
                &self.own_mac,
                peer_mac,
                &request,
                deadline,
            )
            .await
    }

    /// Each other member's MAC with the address its last signed call came
    /// from, for the members that have called (ADR 0029): the list of
    /// satellites checks an announcement against it.
    pub fn member_addresses(&self) -> Vec<(String, IpAddr)> {
        self.other_members()
            .into_iter()
            .filter_map(|(m, _)| Some((m.mac.clone(), self.peer(&m.mac)?.address?)))
            .collect()
    }

    /// The other members of the group this satellite is in now, not
    /// removed, each with the mode its last signed call or answer named;
    /// empty in no group.
    pub fn other_members(&self) -> Vec<(Member, Option<Mode>)> {
        let Some(joined) = self.service.group().joined else {
            return Vec::new();
        };
        joined
            .members
            .into_iter()
            .filter(|m| !m.removed && !same_mac(&m.mac, &self.own_mac))
            .map(|m| {
                let mode = self.peer(&m.mac).and_then(|p| p.mode);
                (m, mode)
            })
            .collect()
    }

    /// Tell the members with these MACs of `group`'s list, all at once, at
    /// the addresses the search heard. Best effort: a member that misses it
    /// takes it at its next exchange.
    async fn tell(&self, group: &Joined, macs: &[String]) {
        let seen = self.seen();
        join_all(macs.iter().map(|mac| async {
            let name = name_of(group, mac);
            let Some(found) = seen.by_mac(mac) else {
                tracing::info!("satellite group: the search doesn't list {name}, so it hears of the change later");
                return;
            };
            if let Err(e) = self
                .put_group(&To::heard(found), group, mac, self.limits.exchange)
                .await
            {
                self.failed(mac, &name, "telling", &e);
            }
        }))
        .await;
    }

    /// Pushes the notes for everyone that changed to every other member
    /// that is listed, reachable and shares notes (ADR 0043). It doesn't
    /// wait: a member that misses it takes the notes at its next exchange.
    /// Nothing a member sent is pushed back, so the push doesn't echo.
    pub fn notes_changed(self: &Arc<Self>, changes: Shared) {
        if changes.notes.is_empty() && changes.removed.is_empty() {
            return;
        }
        let group = self.service.group();
        if !group.share_notes {
            return;
        }
        let Some(joined) = group.joined else {
            return;
        };
        if self.notes().is_none() {
            return;
        }
        let macs: Vec<String> = others(&joined, &self.own_mac)
            .filter(|mac| self.peer(mac).is_some_and(|peer| peer.share_notes))
            .collect();
        let this = self.clone();
        tokio::spawn(async move {
            this.push_notes(&joined, &macs, &changes).await;
        });
    }

    /// Tells the members whenever this satellite's baby monitor turns on or
    /// off, whatever turned it, so their view of it is right before the next
    /// minute's exchange (ADR 0046). Started once, with the monitor.
    pub fn watch_baby_monitor(self: &Arc<Self>) {
        let Some(monitor) = self.baby_monitor() else {
            return;
        };
        let this = self.clone();
        tokio::spawn(async move {
            let mut changes = monitor.watch();
            let mut on = changes.borrow_and_update().on_since.is_some();
            while changes.changed().await.is_ok() {
                let now = changes.borrow_and_update().on_since.is_some();
                if now != on {
                    on = now;
                    this.tell_baby_monitor();
                }
            }
        });
    }

    /// Each other listed member gets a `GetGroup`, whose signed call carries
    /// this satellite's facts; its answer is dropped. It doesn't wait: a
    /// member that misses it learns the facts at its next exchange.
    fn tell_baby_monitor(self: &Arc<Self>) {
        let Some(joined) = self.service.group().joined else {
            return;
        };
        let macs: Vec<String> = others(&joined, &self.own_mac).collect();
        let this = self.clone();
        tokio::spawn(async move {
            let seen = this.seen();
            join_all(macs.iter().map(|mac| async {
                let Some(found) = seen.by_mac(mac) else {
                    return;
                };
                let expect = Self::key_of(&joined, mac);
                let limit = this.limits.exchange;
                if let Err(e) = this
                    .get_group(&To::heard(found), &joined, mac, expect, limit)
                    .await
                {
                    this.failed(mac, &found.friendly_name, "telling", &e);
                }
            }))
            .await;
        });
    }

    async fn push_notes(&self, group: &Joined, macs: &[String], changes: &Shared) {
        let seen = self.seen();
        join_all(macs.iter().map(|mac| async {
            let Some(found) = seen.by_mac(mac) else {
                return;
            };
            if let Err(e) = self
                .put_notes(&To::heard(found), group, mac, changes, self.limits.exchange)
                .await
            {
                self.failed(mac, &found.friendly_name, "sending notes to", &e);
            }
        }))
        .await;
    }

    /// Drops the notes this satellite received from other satellites, once
    /// it is in no group or doesn't share notes (ADR 0043). Called when this
    /// satellite is taken out: its switch, its sharing, or a removal by
    /// another member. Not when the others left or were removed: the last
    /// member keeps the notes. A no-op while it still shares. A failure is
    /// logged, never failing the change.
    pub async fn drop_foreign_notes(&self) {
        let group = self.service.group();
        if group.share_notes && group.joined.is_some() {
            return;
        }
        let Some(store) = self.notes() else {
            return;
        };
        if let Err(e) = store.drop_foreign().await {
            tracing::warn!("satellite group: dropping the notes from other satellites: {e:#}");
        }
    }

    /// Add the satellite with `mac`, which the search found, to the group,
    /// or start a group of the two. The other satellite takes the group
    /// first; this one saves it only then, and the other members hear of it
    /// after.
    ///
    /// It runs to its end even when the dashboard's request goes away: once
    /// the other satellite took the group, this one must save it or take it
    /// back.
    pub async fn add(self: &Arc<Self>, mac: &str) -> Result<(), Refusal> {
        let group = self.clone();
        let mac = mac.to_owned();
        match tokio::spawn(async move { group.adding(&mac).await }).await {
            Ok(added) => added,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(_) => Err(Refusal::Precondition(STOPPING.into())),
        }
    }

    async fn adding(&self, mac: &str) -> Result<(), Refusal> {
        let adding = self
            .begin(Change::Adding)
            .map_err(|_| Refusal::Precondition(ADDING_HERE.into()))?;
        let saved = self.service.group();
        if !saved.on {
            return Err(Refusal::Precondition(OFF_HERE.into()));
        }
        let seen = self.seen();
        let found = seen
            .by_mac(mac)
            .cloned()
            .ok_or_else(|| Refusal::Precondition(NOT_FOUND.into()))?;
        let view = self
            .service
            .group_view(&self.own_mac, &seen, |mac| self.answered_outside(mac));
        let candidate = view
            .candidates
            .iter()
            .find(|c| same_mac(&c.found.mac, mac))
            .ok_or_else(|| Refusal::Precondition(MEMBER_ALREADY.into()))?;
        if !candidate.addable {
            return Err(Refusal::Precondition(
                match candidate.state {
                    CandidateState::InAnotherGroup => IN_A_GROUP_THERE,
                    CandidateState::UpdatePinna => UPDATE_THERE,
                    _ => OFF_THERE,
                }
                .into(),
            ));
        }
        if let Some(why) = &candidate.name_refusal {
            return Err(Refusal::Precondition(why.clone()));
        }

        let own_name = self.own_name();
        let identity = self
            .identity()
            .ok_or_else(|| Refusal::Precondition(NO_KEY.into()))?;
        let own = Member {
            mac: self.own_mac.clone(),
            name: own_name.clone(),
            version: 1,
            removed: false,
            key_hash: Some(identity.key_hash()),
        };
        let mut added = Member {
            mac: mac_form(&found.mac),
            name: found.friendly_name.trim().to_owned(),
            version: 1,
            removed: false,
            key_hash: None,
        };
        let (mut group, started) = match saved.joined {
            None => (
                Joined::start(own, added.clone()).map_err(|e| {
                    tracing::warn!("satellite group: {e:#}");
                    Refusal::Precondition(NO_RANDOM.into())
                })?,
                true,
            ),
            Some(mut joined) => {
                // A member added back takes the next version of its entry,
                // so it wins over its removal everywhere.
                if let Some(known) = joined.members.iter().find(|m| same_mac(&m.mac, mac)) {
                    added.version = next_version(known.version)?;
                }
                model::heard_name(&mut joined.members, &self.own_mac, &own_name);
                joined.members = model::merge(&joined.members, &[added.clone()]).members;
                (joined, false)
            }
        };

        let request = PeerJoinRequest {
            group_id: group.id.clone(),
            key: group.key.bytes().to_vec(),
            members: group.members.iter().map(to_wire).collect(),
            sender_mac: self.own_mac.clone(),
            web_port: self.web_port.into(),
            ..Default::default()
        };
        let (answer, key) = self
            .client
            .join(&To::heard(&found), &identity, request, self.limits.call)
            .await
            .map_err(|failed| join_refused(&added.name, failed))?;
        // The key the satellite showed in the handshake is the one its entry
        // is pinned to (ADR 0041).
        added.key_hash = Some(key);
        if let Some(entry) = group.members.iter_mut().find(|m| same_mac(&m.mac, mac)) {
            entry.key_hash = Some(key);
        }
        // The satellite's own name for itself, which the search may not
        // have heard yet.
        if let Some(entry) = answer.member.as_option() {
            model::heard_name(&mut group.members, mac, &entry.name);
            model::heard_name(std::slice::from_mut(&mut added), mac, &entry.name);
        }

        let saved = if started {
            self.service.start_group(group.clone(), &self.own_mac).await
        } else {
            self.service
                .merge_members(&group.id, &[added.clone()], &self.own_mac)
                .await
                .map(|_| ())
        };
        if let Err(refusal) = saved {
            self.take_back(&group, &To::heard(&found), &added).await;
            return Err(refusal);
        }
        // Whatever it refused before, it is in the group now.
        if started {
            self.reset_outside();
        } else {
            self.outside(mac, false);
        }
        tracing::info!("added {} to the satellite group", added.name);
        drop(adding);

        // The other members hear of it now; the added one has the list.
        if let Some(now) = self.service.group().joined {
            let others = others(&now, &self.own_mac)
                .filter(|m| !same_mac(m, mac))
                .collect::<Vec<_>>();
            self.tell(&now, &others).await;
        }
        Ok(())
    }

    /// `added` took `group`, but this satellite couldn't save it: it left
    /// the group meanwhile, its switch went off, or the write failed. Tell
    /// `added`, signed with the key, that its entry is removed, so it
    /// forgets the group by the rule every member follows. Otherwise it would
    /// stay in a group whose other members don't list it, and whose answers
    /// to its `GetGroup` keep it there. Best effort.
    async fn take_back(&self, group: &Joined, to: &To, added: &Member) {
        let mut back = group.clone();
        let Some(entry) = back
            .members
            .iter_mut()
            .find(|m| same_mac(&m.mac, &added.mac))
        else {
            return;
        };
        let Ok(version) = next_version(entry.version) else {
            return;
        };
        entry.version = version;
        entry.removed = true;
        match self
            .put_group(to, &back, &added.mac, self.limits.exchange)
            .await
        {
            Ok(()) => tracing::info!(
                "satellite group: this satellite couldn't save the group {} took, so {} was \
                 told to forget it",
                added.name,
                added.name
            ),
            Err(e) => self.failed(&added.mac, &added.name, "taking the group back from", &e),
        }
    }

    /// Remove the member with `mac`, and tell every member, the removed one
    /// too, so it forgets the group. A group left with this satellite alone
    /// ends.
    pub async fn remove(&self, mac: &str) -> Result<(), Refusal> {
        if same_mac(mac, &self.own_mac) {
            return Err(Refusal::Invalid(REMOVE_ITSELF.into()));
        }
        let changed = self.service.remove_member(mac, &self.own_mac).await?;
        let to: Vec<String> = changed
            .members
            .iter()
            .filter(|m| !same_mac(&m.mac, &self.own_mac))
            .filter(|m| !m.removed || same_mac(&m.mac, mac))
            .map(|m| m.mac.clone())
            .collect();
        self.tell(&changed, &to).await;
        Ok(())
    }

    /// Turn *Share notes in the group* on or off (ADR 0043). Off drops the
    /// notes received from other satellites; it keeps those saved here.
    pub async fn set_share_notes(&self, share_notes: bool) -> Result<(), Refusal> {
        self.service.set_group_share_notes(share_notes).await?;
        self.drop_foreign_notes().await;
        Ok(())
    }

    /// Turn *Satellite group* on or off. Off leaves the group: the members
    /// are told first, with this satellite's own entry removed, then it
    /// forgets the group.
    pub async fn set_switch(&self, on: bool) -> Result<(), Refusal> {
        if !on && let Some(mut leaving) = self.service.group().joined {
            let own = leaving
                .members
                .iter_mut()
                .find(|m| same_mac(&m.mac, &self.own_mac));
            if let Some(own) = own
                && let Ok(version) = next_version(own.version)
            {
                own.version = version;
                own.removed = true;
                let to: Vec<String> = others(&leaving, &self.own_mac).collect();
                self.tell(&leaving, &to).await;
            }
        }
        self.service.set_group_switch(on).await?;
        self.drop_foreign_notes().await;
        Ok(())
    }
}

/// The MACs of `group`'s members that aren't removed, this satellite aside.
pub fn others<'a>(group: &'a Joined, own_mac: &'a str) -> impl Iterator<Item = String> + 'a {
    group
        .members
        .iter()
        .filter(move |m| !m.removed && !same_mac(&m.mac, own_mac))
        .map(|m| m.mac.clone())
}

/// Whether `mac` is a member of `group` now: listed and not removed.
pub fn is_member(group: &Joined, mac: &str) -> bool {
    group
        .members
        .iter()
        .any(|m| !m.removed && same_mac(&m.mac, mac))
}

/// The name `group` lists for `mac`, for a log line.
fn name_of(group: &Joined, mac: &str) -> String {
    group
        .members
        .iter()
        .find(|m| same_mac(&m.mac, mac))
        .map_or_else(|| mac.to_owned(), |m| m.name.clone())
}

/// Why the satellite being added didn't take the group, for the dashboard.
fn join_refused(name: &str, failed: Failed) -> Refusal {
    match failed {
        Failed::Refused(e) if e.code == connectrpc::ErrorCode::Unavailable => {
            Refusal::Precondition(BUSY_THERE.into())
        }
        // Its refusals are worded for the dashboard that adds it.
        Failed::Refused(e) => Refusal::Precondition(
            e.message
                .unwrap_or_else(|| format!("{name} refused to join the group. Try again.")),
        ),
        Failed::Unreachable(e) => {
            tracing::info!("satellite group: adding {name}: {e}");
            Refusal::Precondition(UNREACHABLE.into())
        }
        Failed::BadAnswer => Refusal::Precondition(UNREACHABLE.into()),
    }
}

/// A member list entry as it travels.
pub fn to_wire(m: &Member) -> PeerMember {
    PeerMember {
        mac: m.mac.clone(),
        name: m.name.clone(),
        version: m.version,
        removed: m.removed,
        key_hash: m.key_hash.map(|hash| hash.to_vec()).unwrap_or_default(),
        ..Default::default()
    }
}

/// A member list entry as it arrived. It goes through `model::merge` before
/// anything reads it. A key hash that isn't 32 bytes is no key hash.
pub fn from_wire(m: &PeerMember) -> Member {
    Member {
        mac: m.mac.clone(),
        name: m.name.clone(),
        version: m.version,
        removed: m.removed,
        key_hash: KeyHash::try_from(m.key_hash.as_slice()).ok(),
    }
}

/// The satellites `seen` lists by MAC, for the members of `group`.
pub fn listed<'a>(seen: &'a Seen, group: &'a Joined, own_mac: &'a str) -> Vec<(String, &'a Found)> {
    others(group, own_mac)
        .filter_map(|mac| seen.by_mac(&mac).map(|found| (mac, found)))
        .collect()
}
