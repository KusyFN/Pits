//! Satellites in a group, in one process: each one's `PeerService` and
//! `AssistantService` on its own port on 127.0.0.1, and a search whose
//! results the test hands it. No test reaches a real satellite on the LAN.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use buffa::{Message as _, MessageField};
use connectrpc::client::{ClientConfig, HttpClient};
use connectrpc::{
    ConnectError, ErrorCode, RequestContext, Server, ServiceRequest, ServiceResult, ServiceStream,
};
use futures::future::BoxFuture;
use pinna_api::peer_call_audio_message::Event as CallAudioEvent;
use pinna_api::peer_delivery::Outcome;
use pinna_api::peer_monitor_message::Event;
use pinna_api::{
    AddGroupMemberRequest, AssistantServiceClient, BabyMonitorMode, GetSatelliteGroupRequest,
    PeerCallAudioMessage, PeerCallAudioRequest, PeerCallEndReason, PeerCallRefusal, PeerDelivery,
    PeerEnvelope, PeerHangUp, PeerHello, PeerJoinRequest, PeerJoinResponse, PeerMemberList,
    PeerMessage, PeerMonitorEndReason, PeerMonitorMessage, PeerMonitorRequest, PeerPickUp,
    PeerPickUpResult, PeerRing, PeerRingResult, PeerSender, PeerService, PeerServiceClient,
    PeerToolCall, PeerToolResult, RemoveGroupMemberRequest, SatelliteGroupView,
    SetSatelliteGroupRequest, TurnOffBabyMonitorRequest,
};
use pinna_audio::live::LiveBuffer;
use tokio::sync::{mpsc, oneshot, watch};

use super::client::{Failed, To, Transport};
use super::envelope::{self, Rpc};
use super::model::{Member, same_mac};
use super::notes::{Changes, Key as NoteKey, NotesStore, Shared, SharedNote, Source};
use super::peer::{NOT_IN_THIS_GROUP, PeerApi};
use super::runtime::{Change, to_wire};
use super::seal::Key;
use super::serve;
use super::tls::{Identity, KeyHash};
use super::{Group, Joined, Limits, exchange};
use crate::assistant_api::AssistantApi;
use crate::auth::Auth;
use crate::call::media::{CallLane, Media};
use crate::call::{
    CallId, Calls, EndReason, Event as CallEvent, Member as CallMember, Refusal as CallRefusal,
    Serving,
};
use crate::mcp::McpServer;
use crate::metrics::Counters;
use crate::monitor::BabyMonitor;
use crate::monitor::Link;
use crate::monitor::phrases::Phrase;
use crate::monitor::play::{Lane, Note, Player};
use crate::satellites::{Found, Seen};
use crate::settings::Mode;
use crate::standalone::AssistLive;
use crate::standalone::service::{Paths, Service};
use crate::tools::message::NO_ONE;
use crate::tools::{Caller, DeviceTools, Surface, ToolKit};
use crate::voice::{ApiCommand, AssistStatus, Input, RunId, Snapshot, Taken};
use pinna_mcp::{ToolOutput, ToolSet};
use serde_json::{Value, json};

/// A `PeerService` client for the TLS port `port` on this machine,
/// presenting `identity` and pinned to `expect`.
fn peer_client(
    port: u16,
    identity: &Identity,
    expect: Option<KeyHash>,
) -> PeerServiceClient<Transport> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let (transport, _) = Transport::new(address, limits().connect, identity, expect).unwrap();
    PeerServiceClient::new(
        transport,
        ClientConfig::new("http://127.0.0.1".parse().unwrap()),
    )
}

fn limits() -> Limits {
    Limits {
        connect: Duration::from_millis(300),
        call: Duration::from_secs(3),
        exchange: Duration::from_secs(2),
        deliver: Duration::from_millis(300),
        run: Duration::from_millis(300),
        stall: Duration::from_secs(5),
    }
}

/// The Brain a satellite hands its messages and device commands to: it
/// records each one and answers messages as told, or never.
struct FakeBrain {
    /// The messages it took, as `(from, text)`.
    took: Mutex<Vec<(String, String)>>,
    /// The device commands it got, by name.
    commands: Mutex<Vec<String>>,
    /// Its answer; `None` keeps every message without answering.
    answer: Mutex<Option<Taken>>,
    /// What the baby monitor's listener said to it, in order (ADR 0046).
    notes: Mutex<Vec<Note>>,
    /// While false, it reads nothing from its queue.
    reading: watch::Sender<bool>,
    /// Its queue.
    inputs: mpsc::Sender<Input>,
    /// What it answers a ring with (ADR 0037).
    ring: Mutex<Result<(), CallRefusal>>,
    /// What it answers a pick-up with: whether the call connects.
    picked: Mutex<bool>,
    /// The call events it got, in order, as short words.
    call_seen: Mutex<Vec<String>>,
}

impl FakeBrain {
    fn start() -> Arc<Self> {
        let (inputs, mut rx) = mpsc::channel(64);
        let (reading, mut reads) = watch::channel(true);
        let brain = Arc::new(Self {
            took: Mutex::default(),
            commands: Mutex::default(),
            answer: Mutex::new(Some(Taken::Played)),
            notes: Mutex::default(),
            reading,
            inputs,
            ring: Mutex::new(Ok(())),
            picked: Mutex::new(true),
            call_seen: Mutex::default(),
        });
        let me = Arc::downgrade(&brain);
        tokio::spawn(async move {
            let mut kept: Vec<oneshot::Sender<Taken>> = Vec::new();
            loop {
                if reads.wait_for(|r| *r).await.is_err() {
                    return;
                }
                let Some(input) = rx.recv().await else { return };
                let Some(me) = me.upgrade() else { return };
                let delivery = match input {
                    Input::Message(delivery) => delivery,
                    Input::Api(cmd) => {
                        me.command(cmd);
                        continue;
                    }
                    Input::Monitor(note) => {
                        me.notes.lock().unwrap().push(note);
                        continue;
                    }
                    Input::Call(event) => {
                        me.call(event);
                        continue;
                    }
                    _ => continue,
                };
                me.took
                    .lock()
                    .unwrap()
                    .push((delivery.from.clone(), delivery.text.clone()));
                match me.answer.lock().unwrap().clone() {
                    Some(taken) => {
                        let _ = delivery.reply.send(taken);
                    }
                    None => kept.push(delivery.reply),
                }
            }
        });
        brain
    }

    fn answers(&self, taken: Option<Taken>) {
        *self.answer.lock().unwrap() = taken;
    }

    /// Record a device command and answer it as a Brain would, for the
    /// commands the tests use; any other is dropped unanswered.
    fn command(&self, cmd: ApiCommand) {
        let (name, reply, snapshot) = match cmd {
            ApiCommand::SetVolume(volume, reply) => (
                format!("SetVolume({volume})"),
                reply,
                Snapshot {
                    volume,
                    ..Snapshot::default()
                },
            ),
            ApiCommand::CancelForGroup(reply) => {
                ("CancelForGroup".into(), reply, Snapshot::default())
            }
            ApiCommand::StopConversation(reply) => {
                ("StopConversation".into(), reply, Snapshot::default())
            }
            ApiCommand::SetTimer { seconds, reply, .. } => {
                self.commands
                    .lock()
                    .unwrap()
                    .push(format!("SetTimer({seconds})"));
                let _ = reply.send(Ok("local-1".into()));
                return;
            }
            other => {
                self.commands.lock().unwrap().push(format!("{other:?}"));
                return;
            }
        };
        self.commands.lock().unwrap().push(name);
        let _ = reply.send(Ok(snapshot));
    }

    fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    /// Stop reading the queue: what comes next waits there.
    async fn pause(&self) {
        self.reading.send_replace(false);
        // It may wait for an input already: hand it one to pass over.
        self.inputs.try_send(Input::Privacy(false)).unwrap();
        while self.inputs.capacity() < self.inputs.max_capacity() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    fn took(&self) -> Vec<(String, String)> {
        self.took.lock().unwrap().clone()
    }

    fn notes(&self) -> Vec<Note> {
        self.notes.lock().unwrap().clone()
    }

    /// Answers the call events as told: a ring with `answer`, a pick-up with
    /// `picked`. Each event is recorded in `call_seen`.
    fn call(&self, event: CallEvent) {
        let seen = match event {
            CallEvent::Ring { from, reply, .. } => {
                let _ = reply.send(*self.ring.lock().unwrap());
                format!("ring {}", from.mac)
            }
            CallEvent::PickUp { mac, reply, .. } => {
                let _ = reply.send(*self.picked.lock().unwrap());
                format!("pick up {mac}")
            }
            CallEvent::HangUp { mac, reason, .. } => format!("hang up {mac} {reason:?}"),
            CallEvent::Media { note, .. } => format!("{note:?}"),
            _ => return,
        };
        self.call_seen.lock().unwrap().push(seen);
    }

    fn rings(&self, answer: Result<(), CallRefusal>) {
        *self.ring.lock().unwrap() = answer;
    }

    fn picks(&self, picked: bool) {
        *self.picked.lock().unwrap() = picked;
    }

    fn call_seen(&self) -> Vec<String> {
        self.call_seen.lock().unwrap().clone()
    }
}

/// A call's lane, which records what reaches it (ADR 0037).
#[derive(Default)]
struct CallRecorded {
    /// The samples pushed to it, in order.
    samples: Mutex<Vec<i16>>,
    /// `open` and `close`, in order.
    calls: Mutex<Vec<&'static str>>,
}

impl CallLane for CallRecorded {
    fn open(&self, _buffer: LiveBuffer) {
        self.calls.lock().unwrap().push("open");
    }

    fn push(&self, samples: Vec<i16>) {
        self.samples.lock().unwrap().extend(samples);
    }

    fn close(&self) {
        self.calls.lock().unwrap().push("close");
    }
}

/// A satellite's live lane, which records what the listener did to it.
#[derive(Default)]
struct Recorded {
    /// The lane's calls, in order: `open`, `reset`, `close`.
    calls: Mutex<Vec<&'static str>>,
    /// Samples pushed to it, in all.
    samples: Mutex<usize>,
}

impl Lane for Recorded {
    fn open(&self) {
        self.calls.lock().unwrap().push("open");
    }

    fn push(&self, samples: Vec<i16>) {
        *self.samples.lock().unwrap() += samples.len();
    }

    fn reset(&self) {
        self.calls.lock().unwrap().push("reset");
    }

    fn close(&self) {
        self.calls.lock().unwrap().push("close");
    }
}

/// One satellite, served on its own port.
struct Sat {
    name: String,
    mac: String,
    port: u16,
    service: Arc<Service>,
    group: Arc<Group>,
    assistant: AssistantServiceClient<HttpClient>,
    /// Its `PeerService`, on its own TLS port once it is listening.
    peer_api: Arc<PeerApi>,
    /// The port its TLS listener is on, once `listen` has run, and the
    /// listener until then: bound at the start, so the group names its port.
    peer_port: std::sync::OnceLock<u16>,
    peer_listener: std::sync::Mutex<Option<tokio::net::TcpListener>>,
    seen: watch::Sender<Seen>,
    status: watch::Sender<Snapshot>,
    brain: Arc<FakeBrain>,
    /// Its `/mcp`, which runs the other members' calls.
    mcp: Arc<McpServer>,
    /// The owner's say on a Join, and its windows (ADR 0029).
    auth: Arc<Auth>,
    /// Its baby monitor, off until a test turns it on.
    monitor: Arc<BabyMonitor>,
    /// The room it plays for another member (ADR 0046), and the lane it plays on.
    listener: Player,
    lane: Arc<Recorded>,
    /// Its calls between members (ADR 0037): the microphone it serves, and
    /// the lane a call's audio from the other side plays on.
    calls: Arc<Calls>,
    call_lane: Arc<CallRecorded>,
    counters: Counters,
    _inputs: mpsc::Receiver<Input>,
    _dir: tempfile::TempDir,
}

impl Sat {
    async fn start(n: u8, name: &str) -> Self {
        Self::start_with(n, name, limits()).await
    }

    async fn start_with(n: u8, name: &str, limits: Limits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Standalone, with a checked voice: it takes messages.
        let (status, status_rx) = watch::channel(Snapshot {
            mode: Mode::Standalone,
            friendly_name: name.into(),
            // A listener refuses at volume 0, so the harness starts above it.
            volume: 50,
            assist: AssistStatus {
                slots: pinna_assist::presets::Slots::all(true),
                ..AssistStatus::default()
            },
            ..Snapshot::default()
        });
        let service = Service::load(
            Paths::beside(&dir.path().join("settings.toml")),
            status_rx.clone(),
        );
        let (seen, seen_rx) = watch::channel(Seen::default());
        let server = Server::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let mac = format!("02:00:00:00:00:{n:02x}");
        let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_port = peer_listener.local_addr().unwrap().port();
        let group = Arc::new(Group::new(
            service.clone(),
            &mac,
            port,
            peer_port,
            status_rx.clone(),
            seen_rx.clone(),
            limits,
        ));
        let monitor = Arc::new(BabyMonitor::default());
        group.set_baby_monitor(monitor.clone());
        group.watch_baby_monitor();
        let calls = Arc::new(Calls::new(0.0));
        calls.set_group(group.clone());
        let (inputs, inputs_rx) = mpsc::channel(8);
        let brain = FakeBrain::start();
        let lane = Arc::new(Recorded::default());
        let listener = Player::new(
            group.clone(),
            monitor.clone(),
            Some(lane.clone()),
            brain.inputs.clone(),
        );
        listener.set_calls(calls.clone());
        let assistant = AssistantApi::new(service.clone(), inputs)
            .with_satellites(seen_rx, mac.clone())
            .with_group(group.clone())
            .with_baby_monitor(monitor.clone())
            .with_listener(listener.clone());
        let counters = Counters::default();
        let mcp = Arc::new(McpServer::new(
            service.clone(),
            brain.inputs.clone(),
            status_rx,
            ToolKit::new(counters.clone())
                .with_group(group.clone())
                .with_listener(listener.clone()),
            "0.4.0",
        ));
        let auth = Auth::new(service.clone(), &mac, brain.inputs.clone());
        let router = crate::assistant_api::router(Arc::new(assistant));
        tokio::spawn(async move { server.serve(router).await });
        let peer_api = Arc::new(
            PeerApi::new(group.clone())
                .with_auth(auth.clone())
                .with_brain(brain.inputs.clone())
                .with_tools(mcp.clone())
                .with_monitor(monitor.clone())
                .with_calls(calls.clone()),
        );
        let url = format!("http://127.0.0.1:{port}");
        let config = || ClientConfig::new(url.parse().unwrap());
        Self {
            name: name.into(),
            mac,
            port,
            service,
            group,
            assistant: AssistantServiceClient::new(HttpClient::plaintext(), config()),
            peer_api,
            peer_port: std::sync::OnceLock::new(),
            peer_listener: std::sync::Mutex::new(Some(peer_listener)),
            seen,
            status,
            brain,
            mcp,
            auth,
            monitor,
            listener,
            lane,
            calls,
            call_lane: Arc::new(CallRecorded::default()),
            counters,
            _inputs: inputs_rx,
            _dir: dir,
        }
    }

    /// Satellites `1..=n`, each with Satellite group on.
    async fn switched_on(names: &[&str]) -> Vec<Self> {
        let mut sats = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let sat = Self::start(i as u8 + 1, name).await;
            sat.service.set_group_switch(true).await.unwrap();
            sat.listen().await;
            sats.push(sat);
        }
        sats
    }

    /// This satellite's TLS key: its identity in the group. Made by the
    /// switch, which `listen` needs; a satellite that is off presents a key
    /// of its own, which no member has.
    fn identity(&self) -> Identity {
        self.service
            .group()
            .tls
            .unwrap_or_else(|| Identity::generate().unwrap())
    }

    /// Serve `PeerService` on a TLS port of its own, as the satellite does
    /// once its switch is on (ADR 0041).
    async fn listen(&self) {
        // Once: a satellite that switched on twice is still listening.
        let Some(listener) = self.peer_listener.lock().unwrap().take() else {
            return;
        };
        self.peer_port
            .set(listener.local_addr().unwrap().port())
            .unwrap();
        let tls = self.identity().server_config().unwrap();
        let app = serve::app(self.peer_api.clone());
        tokio::spawn(serve::serve(listener, app, tls));
    }

    /// A `PeerService` client for calls to this satellite that come from
    /// `from`: it presents `from`'s key, and pins this satellite's.
    fn peer_as(&self, from: &Sat) -> PeerServiceClient<Transport> {
        // The port its group names: the listener is bound at the start.
        let port = self.group.sender().peer_port as u16;
        peer_client(port, &from.identity(), Some(self.identity().key_hash()))
    }

    /// A `PeerService` client for calls to this satellite from itself.
    fn peer(&self) -> PeerServiceClient<Transport> {
        self.peer_as(self)
    }

    /// What another satellite's search lists for this one now. Its MAC in
    /// upper case, as some records have it.
    fn found(&self) -> Found {
        Found {
            name: self.name.to_lowercase(),
            host: self.name.to_lowercase(),
            friendly_name: self.name.clone(),
            board: "Echo Dot (2nd Gen)".into(),
            mac: self.mac.to_uppercase(),
            version: "0.4.0".into(),
            web_port: self.port,
            url: String::new(),
            ipv4: vec![Ipv4Addr::LOCALHOST],
            ipv6: Vec::new(),
            group: self.service.group().record(),
            peer_port: self.peer_port.get().copied(),
            missed: 0,
        }
    }

    /// The next search finds these satellites, as they are.
    fn finds(&self, others: &[&Sat]) {
        self.finds_as(others.iter().map(|o| o.found()).collect());
    }

    /// The next search finds exactly this.
    fn finds_as(&self, found: Vec<Found>) {
        self.seen.send_modify(|seen| {
            seen.searched = true;
            seen.on_network = true;
            seen.search += 1;
            seen.satellites = found;
        });
    }

    fn joined(&self) -> Option<Joined> {
        self.service.group().joined
    }

    /// The group's id, and its members as `(name, removed)` by MAC.
    fn members(&self) -> Vec<(String, bool)> {
        self.joined()
            .map(|j| {
                j.members
                    .iter()
                    .map(|m| (m.mac.clone(), m.removed))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The members not removed, by MAC.
    fn current(&self) -> Vec<String> {
        self.members()
            .into_iter()
            .filter(|(_, removed)| !removed)
            .map(|(mac, _)| mac)
            .collect()
    }

    async fn add(&self, other: &Sat) -> Result<SatelliteGroupView, ConnectError> {
        self.assistant
            .add_group_member(AddGroupMemberRequest {
                mac: other.found().mac,
                ..Default::default()
            })
            .await
            .map(|r| {
                r.into_view()
                    .to_owned_message()
                    .group
                    .into_option()
                    .unwrap()
            })
    }

    async fn remove(&self, other: &Sat) -> Result<SatelliteGroupView, ConnectError> {
        self.assistant
            .remove_group_member(RemoveGroupMemberRequest {
                mac: other.mac.clone(),
                ..Default::default()
            })
            .await
            .map(|r| {
                r.into_view()
                    .to_owned_message()
                    .group
                    .into_option()
                    .unwrap()
            })
    }

    async fn view(&self) -> SatelliteGroupView {
        self.assistant
            .get_satellite_group(GetSatelliteGroupRequest::default())
            .await
            .unwrap()
            .into_view()
            .to_owned_message()
            .group
            .into_option()
            .unwrap()
    }

    /// The minute's exchange after the search the satellite last saw.
    async fn exchange(&self, last: Option<u64>) {
        exchange::once(&self.group, &self.group.seen(), last).await;
    }

    fn search(&self) -> u64 {
        self.seen.borrow().search
    }

    /// Gives this satellite an in-memory notes store and turns *Share notes
    /// in the group* on, which is off by default (ADR 0043).
    async fn with_notes(&self) {
        self.group.set_notes(Arc::new(MemoryNotes::new(&self.mac)));
        self.group.set_share_notes(true).await.unwrap();
    }

    /// The notes for everyone this satellite holds.
    fn notes(&self) -> Shared {
        self.group.notes().unwrap().shared()
    }

    /// Saves a note for everyone here, as voice or the dashboard does, and
    /// pushes it to the members at once (ADR 0043).
    async fn save(&self, id: u64, text: &str, revision: u64) {
        let note = note(&self.mac, id, text, revision);
        self.group
            .notes()
            .unwrap()
            .merge(note.clone())
            .await
            .unwrap();
        self.group.notes_changed(note);
    }

    /// Removes a note for everyone here and pushes the removal at once.
    async fn remove_note(&self, id: u64) {
        let removal = Shared {
            notes: BTreeMap::new(),
            removed: BTreeSet::from([key(&self.mac, id)]),
        };
        self.group
            .notes()
            .unwrap()
            .merge(removal.clone())
            .await
            .unwrap();
        self.group.notes_changed(removal);
    }

    /// A signed call to this satellite, as `from` would make it with
    /// `group`'s key.
    fn sealed(group: &Joined, from: &Sat, rpc: Rpc, body: &impl buffa::Message) -> PeerEnvelope {
        envelope::seal(group, &from.mac, rpc.call(), body)
    }

    /// `from`'s message to this satellite, signed with `group`'s key, and
    /// this satellite's signed answer, opened.
    async fn deliver(&self, group: &Joined, from: &Sat, text: &str) -> PeerDelivery {
        let message = PeerMessage {
            sender: hello(from).sender,
            text: text.into(),
            ..Default::default()
        };
        let answer = self
            .peer_as(from)
            .deliver(Self::sealed(group, from, Rpc::Deliver, &message))
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(same_mac(&answer.sender_mac, &self.mac));
        envelope::open(group, Rpc::Deliver.answer(), (&answer).into()).unwrap()
    }

    /// `from`'s call of `tool` to this satellite, signed with `group`'s
    /// key, and this satellite's signed result, opened.
    async fn called(
        &self,
        group: &Joined,
        from: &Sat,
        tool: &str,
        arguments: &str,
    ) -> PeerToolResult {
        let call = PeerToolCall {
            sender: hello(from).sender,
            tool: tool.into(),
            arguments_json: arguments.into(),
            ..Default::default()
        };
        let answer = self
            .peer_as(from)
            .call(Self::sealed(group, from, Rpc::Call, &call))
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(same_mac(&answer.sender_mac, &self.mac));
        envelope::open(group, Rpc::Call.answer(), (&answer).into()).unwrap()
    }

    /// Switch this satellite's own tool `name` on or off.
    /// Whether the listener has said something that `is` matches (ADR 0046).
    fn monitor_said(&self, is: impl Fn(&Note) -> bool) -> bool {
        self.brain.notes().iter().any(is)
    }

    async fn switch_tool(&self, name: &str, on: bool) {
        self.service
            .update(crate::standalone::service::AssistantPatch {
                tools: Some([(name.to_owned(), on)].into()),
                ..Default::default()
            })
            .await
            .unwrap();
    }
}

/// The device tools `sat`'s brain gets, on `surface`.
fn tools_on(sat: &Sat, surface: Surface) -> DeviceTools {
    let caller = match surface {
        Surface::Run => Caller::Run(RunId(1)),
        Surface::Mcp => Caller::Mcp,
    };
    DeviceTools::new(
        &ToolKit::new(crate::metrics::Counters::default())
            .with_group(sat.group.clone())
            .with_listener(sat.listener.clone()),
        mpsc::channel(64).0,
        sat.status.subscribe(),
        Arc::new(AssistLive::empty()),
        surface,
        caller,
    )
}

/// Whether `sat`'s brain is offered `send_message`.
async fn offered(sat: &Sat) -> bool {
    tools_on(sat, Surface::Run)
        .specs()
        .await
        .iter()
        .any(|s| s.name == "send_message")
}

/// `sat`'s brain calls `send_message`.
async fn send(sat: &Sat, args: Value) -> ToolOutput {
    tools_on(sat, Surface::Run).call("send_message", args).await
}

/// A delivery's outcome and reason.
fn outcome(delivery: &PeerDelivery) -> (Outcome, &str) {
    (
        delivery.outcome.as_known().unwrap(),
        delivery.reason.as_str(),
    )
}

/// The notes for everyone in memory, merged by the pure rule (ADR 0043).
struct MemoryNotes {
    /// This satellite's MAC: its own notes stay when the group is left.
    own: String,
    shared: Mutex<Shared>,
}

impl MemoryNotes {
    fn new(own: &str) -> Self {
        Self {
            own: own.into(),
            shared: Mutex::new(Shared::default()),
        }
    }
}

impl NotesStore for MemoryNotes {
    fn shared(&self) -> Shared {
        self.shared.lock().unwrap().clone()
    }

    fn merge(&self, remote: Shared) -> BoxFuture<'_, anyhow::Result<Changes>> {
        Box::pin(async move { Ok(self.shared.lock().unwrap().merge(&remote)) })
    }

    fn drop_foreign(&self) -> BoxFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.shared.lock().unwrap().drop_foreign(&self.own);
            Ok(())
        })
    }
}

fn key(origin: &str, id: u64) -> NoteKey {
    NoteKey {
        origin: origin.into(),
        id,
    }
}

/// A note as `origin` saved it.
fn note(origin: &str, id: u64, text: &str, revision: u64) -> Shared {
    Shared {
        notes: BTreeMap::from([(
            key(origin, id),
            SharedNote {
                text: text.into(),
                saved_unix_ms: 1_000,
                source: Source::Voice,
                revision,
            },
        )]),
        removed: BTreeSet::new(),
    }
}

/// Waits for what the group pushes in the background to arrive.
async fn arrives(mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the notes didn't arrive in time");
}

/// Every satellite's search finds every other one, as they are now.
fn all_find(sats: &[&Sat]) {
    for sat in sats {
        let others: Vec<&Sat> = sats.iter().copied().filter(|o| o.mac != sat.mac).collect();
        sat.finds(&others);
    }
}

fn macs(sats: &[&Sat]) -> Vec<String> {
    let mut macs: Vec<String> = sats.iter().map(|s| s.mac.clone()).collect();
    macs.sort();
    macs
}

fn hello(sat: &Sat) -> PeerHello {
    PeerHello {
        sender: MessageField::some(PeerSender {
            web_port: sat.port.into(),
            peer_port: sat.group.sender().peer_port,
            mode: pinna_api::Mode::MODE_STANDALONE.into(),
            has_password: sat.group.sender().has_password,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// `sat`'s next search finds `found`, and its exchange follows the search
/// `last` saw.
async fn search(sat: &Sat, found: Vec<Found>, last: &mut Option<u64>) {
    sat.finds_as(found);
    sat.exchange(*last).await;
    *last = Some(sat.search());
}

/// The first satellite adds every other one, each one's search finding all.
async fn grouped(sats: &[&Sat]) {
    all_find(sats);
    for other in &sats[1..] {
        sats[0].add(other).await.unwrap();
        all_find(sats);
    }
    for sat in sats {
        assert_eq!(sat.current(), macs(sats), "{}", sat.name);
    }
}

#[tokio::test]
async fn add_starts_a_group_of_the_two_with_one_key() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    all_find(&[a, b]);
    let view = a.add(b).await.unwrap();
    assert!(view.in_group);
    // Each search still lists the other as in no group, from before the
    // Add: neither is offered as a satellite that left.
    assert_eq!(view.candidates, []);
    assert_eq!(b.view().await.candidates, []);
    let e = a.add(b).await.unwrap_err();
    assert_eq!(
        e.message.as_deref(),
        Some("That satellite is in this group already.")
    );
    let names: Vec<(&str, bool)> = view
        .members
        .iter()
        .map(|m| (m.name.as_str(), m.this_satellite))
        .collect();
    assert_eq!(names, [("Hall", true), ("Kitchen", false)]);
    // The satellite added answered Join; its mode isn't known before its
    // first signed answer.
    let (ja, jb) = (a.joined().unwrap(), b.joined().unwrap());
    assert_eq!(ja.id, jb.id);
    assert_eq!(ja.key, jb.key);
    assert_eq!(ja.members, jb.members);
    assert_eq!(
        ja.members,
        [
            Member {
                key_hash: Some(a.identity().key_hash()),
                mac: a.mac.clone(),
                name: "Hall".into(),
                version: 1,
                removed: false
            },
            Member {
                key_hash: Some(b.identity().key_hash()),
                mac: b.mac.clone(),
                name: "Kitchen".into(),
                version: 1,
                removed: false
            },
        ]
    );
    // Both records name the group now.
    assert_eq!(a.found().group, Some(ja.id.clone()));
    assert_eq!(b.found().group, Some(ja.id));
}

#[tokio::test]
async fn a_third_satellite_joins_and_every_member_hears_of_it() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    all_find(&[a, b, c]);
    a.add(b).await.unwrap();
    all_find(&[a, b, c]);
    // B adds C: A hears of it from B, at once.
    b.add(c).await.unwrap();
    for sat in [a, b, c] {
        assert_eq!(sat.current(), macs(&[a, b, c]), "{}", sat.name);
    }
    // A's view has B's mode from B's call, and when it called. C hasn't
    // called A or answered it yet.
    let view = a.view().await;
    let kitchen = view.members.iter().find(|m| m.name == "Kitchen").unwrap();
    assert_eq!(
        kitchen.mode.map(|m| m.as_known()),
        Some(Some(pinna_api::Mode::MODE_STANDALONE))
    );
    assert!(kitchen.last_seen_unix_ms > 0);
    let office = view.members.iter().find(|m| m.name == "Office").unwrap();
    assert_eq!((office.mode, office.last_seen_unix_ms), (None, 0));
    let hall = view.members.iter().find(|m| m.this_satellite).unwrap();
    assert_eq!((hall.mode, hall.last_seen_unix_ms), (None, 0));
    // A's exchange asks C too, and C's signed answer brings its mode.
    a.exchange(None).await;
    let view = a.view().await;
    let office = view.members.iter().find(|m| m.name == "Office").unwrap();
    assert_eq!(
        office.mode.map(|m| m.as_known()),
        Some(Some(pinna_api::Mode::MODE_STANDALONE))
    );
    assert!(office.last_seen_unix_ms > 0);
}

#[tokio::test]
async fn a_member_is_offered_as_left_only_once_it_refused_and_can_be_added_back() {
    use pinna_api::satellite_group_candidate::State;
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let id = a.joined().unwrap().id;
    // C was reset: in no group, with its switch on.
    c.service.forget_group(&id).await.unwrap();
    let candidates = |view: &SatelliteGroupView| -> Vec<(String, Option<State>, bool)> {
        view.candidates
            .iter()
            .map(|c| {
                (
                    c.satellite.friendly_name.clone(),
                    c.state.as_known(),
                    c.addable,
                )
            })
            .collect()
    };
    // Its record alone doesn't make it one that left.
    a.finds(&[b, c]);
    assert_eq!(candidates(&a.view().await), []);
    // Its refusal after a search that listed it outside the group does.
    let mut last = Some(a.search());
    search(a, vec![b.found(), c.found()], &mut last).await;
    assert_eq!(
        candidates(&a.view().await),
        [("Office".into(), Some(State::STATE_LEFT_THE_GROUP), true)]
    );
    // B's search and exchange count it outside too.
    let mut last_b = Some(b.search());
    search(b, vec![a.found(), c.found()], &mut last_b).await;
    assert_eq!(
        candidates(&b.view().await),
        [("Office".into(), Some(State::STATE_LEFT_THE_GROUP), true)]
    );
    // Added back on A, while both searches still list it as in no group.
    let view = a.add(c).await.unwrap();
    assert_eq!(candidates(&view), []);
    for sat in [a, b, c] {
        assert_eq!(sat.current(), macs(&[a, b, c]), "{}", sat.name);
    }
    // B heard of it through A's list: Office is a member there too, not a
    // satellite to add.
    assert_eq!(candidates(&b.view().await), []);
    let refusal = b.add(c).await.unwrap_err();
    assert_eq!(refusal.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        refusal.message.as_deref(),
        Some("That satellite is in this group already.")
    );
}

#[tokio::test]
async fn add_is_refused_before_the_call_when_the_search_says_no() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch"]).await;
    let (a, b, c, d) = (&s[0], &s[1], &s[2], &s[3]);
    let refusal = |e: ConnectError| (e.code, e.message.unwrap_or_default());
    // Not found by the search.
    a.finds(&[]);
    let (code, why) = refusal(a.add(b).await.unwrap_err());
    assert_eq!(code, ErrorCode::FailedPrecondition);
    assert!(why.starts_with("The search doesn't list"), "{why}");

    // Off there: no group key in its record.
    let mut off = b.found();
    off.group = None;
    // In another group.
    let mut other = c.found();
    other.group = Some("ffeeddccbbaa99887766554433221100".into());
    // Its friendly name is this satellite's.
    let mut same_name = d.found();
    same_name.friendly_name = "hall".into();
    a.finds_as(vec![off, other, same_name]);
    let (_, why) = refusal(a.add(b).await.unwrap_err());
    assert!(
        why.starts_with("Satellite group is off on the satellite being added"),
        "{why}"
    );
    let (_, why) = refusal(a.add(c).await.unwrap_err());
    assert!(
        why.starts_with("The satellite being added is in a group already"),
        "{why}"
    );
    let (_, why) = refusal(a.add(d).await.unwrap_err());
    assert_eq!(
        why,
        "It has the same name as this satellite, Hall. Rename it first on its dashboard."
    );

    // Off here.
    a.service.set_group_switch(false).await.unwrap();
    a.finds(&[b]);
    let (_, why) = refusal(a.add(b).await.unwrap_err());
    assert!(
        why.starts_with("Satellite group is off on this satellite"),
        "{why}"
    );
    for sat in [a, b, c, d] {
        assert_eq!(sat.joined(), None);
    }
}

/// A's Add of B, while A's search still lists B as addable. It is refused
/// with a sentence for the dashboard, and changes nothing.
async fn add_refused(a: &Sat, b: &Sat) -> String {
    let mut found = b.found();
    found.group = Some(String::new());
    a.finds_as(vec![found]);
    let e = a.add(b).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::FailedPrecondition, "{e}");
    assert_eq!(a.joined(), None);
    e.message.unwrap()
}

#[tokio::test]
async fn every_join_refusal_reaches_the_dashboard_and_changes_nothing() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);

    // Its switch went off since the search.
    b.service.set_group_switch(false).await.unwrap();
    assert_eq!(
        add_refused(a, b).await,
        "Satellite group is off on the satellite being added. Switch it on there first."
    );
    b.service.set_group_switch(true).await.unwrap();
    b.listen().await;

    // It is adding a satellite itself.
    let adding = b.group.begin(Change::Adding).unwrap();
    assert_eq!(
        add_refused(a, b).await,
        "The satellite being added is adding or joining another one. Try again in a moment."
    );
    drop(adding);

    // It joined another group since the search.
    all_find(&[b, c]);
    b.add(c).await.unwrap();
    assert!(
        add_refused(a, b)
            .await
            .starts_with("The satellite being added is in a group already.")
    );

    // It doesn't answer.
    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut found = b.found();
    found.peer_port = Some(gone.local_addr().unwrap().port());
    found.group = Some(String::new());
    drop(gone);
    a.finds_as(vec![found]);
    let e = a.add(b).await.unwrap_err();
    assert!(e.message.unwrap().contains("didn't answer"));
    assert_eq!(a.joined(), None);

    // The search heard no address for it: it didn't answer either, rather
    // than refuse.
    let mut found = b.found();
    found.ipv4.clear();
    found.group = Some(String::new());
    a.finds_as(vec![found]);
    let e = a.add(b).await.unwrap_err();
    assert!(e.message.unwrap().contains("didn't answer"));
    assert_eq!(a.joined(), None);
}

/// A satellite's `PeerService` that runs `then` once the satellite took a
/// group, before its answer to `Join` leaves.
struct AfterJoin {
    inner: PeerApi,
    then: Box<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>,
}

#[allow(refining_impl_trait)]
impl PeerService for AfterJoin {
    async fn join(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerJoinRequest>,
    ) -> ServiceResult<PeerJoinResponse> {
        let answer = self.inner.join(ctx, request).await?;
        (self.then)().await;
        Ok(answer)
    }

    async fn get_group(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.get_group(ctx, request).await
    }

    async fn put_group(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.put_group(ctx, request).await
    }

    async fn get_notes(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.get_notes(ctx, request).await
    }

    async fn put_notes(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.put_notes(ctx, request).await
    }

    async fn deliver(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.deliver(ctx, request).await
    }

    async fn call(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.call(ctx, request).await
    }

    async fn monitor(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<ServiceStream<PeerEnvelope>> {
        self.inner.monitor(ctx, request).await
    }

    async fn monitor_off(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.monitor_off(ctx, request).await
    }

    async fn ring(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.ring(ctx, request).await
    }

    async fn pick_up(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.pick_up(ctx, request).await
    }

    async fn hang_up(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<PeerEnvelope> {
        self.inner.hang_up(ctx, request).await
    }

    async fn call_audio(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, PeerEnvelope>,
    ) -> ServiceResult<ServiceStream<PeerEnvelope>> {
        self.inner.call_audio(ctx, request).await
    }
}

/// What a search lists for `sat` when `then` runs once it took a group, before
/// its answer to `Join` leaves.
async fn found_after_join(
    sat: &Sat,
    then: impl Fn() -> BoxFuture<'static, ()> + Send + Sync + 'static,
) -> Found {
    // A member that answers over TLS with a key of its own, as a satellite does.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut found = sat.found();
    found.peer_port = Some(listener.local_addr().unwrap().port());
    let api = AfterJoin {
        inner: PeerApi::new(sat.group.clone()),
        then: Box::new(then),
    };
    let router = connectrpc::Router::new().add_service(Arc::new(api));
    let app = axum::Router::new().fallback_service(router.into_axum_service());
    let tls = Identity::generate().unwrap().server_config().unwrap();
    tokio::spawn(serve::serve(listener, app, tls));
    found
}

#[tokio::test]
async fn a_satellite_added_to_a_group_this_one_couldnt_save_forgets_it() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);

    // A starts a group with C, and its switch goes off while C joins.
    let service = a.service.clone();
    let found = found_after_join(c, move || {
        let service = service.clone();
        Box::pin(async move {
            service.set_group_switch(false).await.unwrap();
        })
    })
    .await;
    a.finds_as(vec![found]);
    let e = a.add(c).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::FailedPrecondition, "{e}");
    // C was told, signed with the key, that its entry is removed.
    assert_eq!((a.joined(), c.joined()), (None, None));
    assert_eq!(c.found().group, Some(String::new()));

    // A adds C to its group with B, and leaves that group while C joins.
    a.service.set_group_switch(true).await.unwrap();
    a.listen().await;
    grouped(&[a, b]).await;
    let id = a.joined().unwrap().id;
    let service = a.service.clone();
    let found = found_after_join(c, move || {
        let (service, id) = (service.clone(), id.clone());
        Box::pin(async move {
            service.forget_group(&id).await.unwrap();
        })
    })
    .await;
    a.finds_as(vec![b.found(), found]);
    let e = a.add(c).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Aborted, "{e}");
    assert_eq!((a.joined(), c.joined()), (None, None));
    assert_eq!(b.current(), macs(&[a, b]));
}

#[tokio::test]
async fn a_signed_call_records_where_it_came_from() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    // Join is unsigned: B knows nothing of A yet.
    assert_eq!(b.group.peer(&a.mac), None);
    let group = a.joined().unwrap();
    b.peer_as(a)
        .get_group(Sat::sealed(&group, a, Rpc::GetGroup, &hello(a)))
        .await
        .unwrap();
    let peer = b.group.peer(&a.mac).unwrap();
    assert_eq!(peer.address, Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert_eq!(peer.web_port, Some(a.port));
    assert_eq!(peer.mode, Some(Mode::Standalone));
    // An IPv4 address that arrived in IPv6 form is kept as IPv4.
    let sender = hello(a).sender.into_option().unwrap();
    b.group.heard(
        &a.mac,
        &sender,
        Some("::ffff:192.168.1.20".parse().unwrap()),
    );
    assert_eq!(
        b.group.peer(&a.mac).unwrap().address,
        Some("192.168.1.20".parse().unwrap())
    );
}

#[tokio::test]
async fn join_takes_only_a_whole_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    let both = Joined::start(
        Member {
            key_hash: None,
            mac: a.mac.clone(),
            name: "Hall".into(),
            version: 1,
            removed: false,
        },
        Member {
            key_hash: None,
            mac: b.mac.clone(),
            name: "Kitchen".into(),
            version: 1,
            removed: false,
        },
    )
    .unwrap();
    let request = |group: &Joined, key: Vec<u8>| PeerJoinRequest {
        group_id: group.id.clone(),
        key,
        members: group.members.iter().map(to_wire).collect(),
        sender_mac: a.mac.clone(),
        web_port: a.port.into(),
        ..Default::default()
    };
    let code = |r: Result<_, ConnectError>| r.map(|_| ()).unwrap_err().code;

    let short = request(&both, vec![1; 31]);
    assert_eq!(
        code(b.peer_as(a).join(short).await),
        ErrorCode::InvalidArgument
    );
    let without_b = Joined {
        members: both.members[..1].to_vec(),
        ..both.clone()
    };
    let bad = request(&without_b, both.key.bytes().to_vec());
    assert_eq!(
        code(b.peer_as(a).join(bad).await),
        ErrorCode::InvalidArgument
    );
    assert_eq!(b.joined(), None);

    let good = request(&both, both.key.bytes().to_vec());
    let own = b.peer_as(a).join(good.clone()).await.unwrap();
    let own = own
        .into_view()
        .to_owned_message()
        .member
        .into_option()
        .unwrap();
    assert_eq!(
        (own.mac.as_str(), own.name.as_str()),
        (b.mac.as_str(), "Kitchen")
    );
    assert_eq!(b.joined().unwrap().key, both.key);
    // In a group now.
    assert_eq!(
        code(b.peer_as(a).join(good).await),
        ErrorCode::FailedPrecondition
    );
}

#[tokio::test]
async fn two_satellites_that_add_each_other_at_once_both_fail() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    all_find(&[a, b]);
    // Each takes its own Add's turn before either Join arrives.
    let (ab, ba) = tokio::join!(a.group.add(&b.mac), b.group.add(&a.mac));
    for refusal in [ab.unwrap_err(), ba.unwrap_err()] {
        assert!(
            refusal.sentence().ends_with("Try again in a moment."),
            "{refusal}"
        );
    }
    assert_eq!((a.joined(), b.joined()), (None, None));
    // Once one tries again, it works.
    a.add(b).await.unwrap();
    assert_eq!(a.joined().unwrap().id, b.joined().unwrap().id);
}

#[tokio::test]
async fn two_adds_on_two_members_at_once_both_stay() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch"]).await;
    let (a, b, c, d) = (&s[0], &s[1], &s[2], &s[3]);
    grouped(&[a, b]).await;
    all_find(&[a, b, c, d]);
    let (ac, bd) = tokio::join!(a.add(c), b.add(d));
    ac.unwrap();
    bd.unwrap();
    // C and D may not know of each other yet; one exchange settles it.
    all_find(&[a, b, c, d]);
    for sat in [a, b, c, d] {
        sat.exchange(None).await;
    }
    for sat in [a, b, c, d] {
        assert_eq!(sat.current(), macs(&[a, b, c, d]), "{}", sat.name);
        assert_eq!(sat.joined().unwrap().members, a.joined().unwrap().members);
    }
}

#[tokio::test]
async fn a_removed_member_hears_it_and_forgets_the_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let view = a.remove(c).await.unwrap();
    assert_eq!(view.members.len(), 2);
    assert_eq!(c.joined(), None);
    // Its switch stays on: it can be added again.
    assert_eq!(c.found().group, Some(String::new()));
    for sat in [a, b] {
        assert_eq!(sat.current(), macs(&[a, b]));
        // The removal stays in the list, at the next version.
        let entry = sat
            .joined()
            .unwrap()
            .members
            .into_iter()
            .find(|m| m.mac == c.mac)
            .unwrap();
        assert!(entry.removed && entry.version == 2, "{entry:?}");
    }

    // Added back, at the version after its removal.
    all_find(&[a, b, c]);
    b.add(c).await.unwrap();
    for sat in [a, b, c] {
        assert_eq!(sat.current(), macs(&[a, b, c]), "{}", sat.name);
        let entry = sat
            .joined()
            .unwrap()
            .members
            .into_iter()
            .find(|m| m.mac == c.mac)
            .unwrap();
        assert_eq!((entry.version, entry.removed), (3, false));
    }

    // This satellite leaves with the switch, not by removing itself.
    let e = a.remove(a).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[tokio::test]
async fn a_group_left_with_one_member_ends() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let view = a.remove(b).await.unwrap();
    assert!(!view.in_group);
    assert_eq!((a.joined(), b.joined()), (None, None));
    assert_eq!(a.found().group, Some(String::new()));
}

#[tokio::test]
async fn the_exchange_takes_the_names_the_search_heard_without_a_new_version() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let before = a.joined().unwrap().members;
    let mut renamed = b.found();
    renamed.friendly_name = "Cuisine".into();
    a.status.send_modify(|s| s.friendly_name = "Hallway".into());
    let mut last = Some(a.search());
    search(a, vec![renamed], &mut last).await;
    let after = a.joined().unwrap().members;
    let names: Vec<(&str, u64)> = after.iter().map(|m| (m.name.as_str(), m.version)).collect();
    assert_eq!(
        names,
        [
            ("Hallway", before[0].version),
            ("Cuisine", before[1].version)
        ]
    );
    // B keeps the names its own search heard.
    assert_eq!(b.joined().unwrap().members, before);
}

#[tokio::test]
async fn a_removed_member_that_was_off_learns_it_at_its_next_exchange() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    // C is off while A removes it: A's search doesn't list it.
    a.finds(&[b]);
    a.remove(c).await.unwrap();
    assert!(c.joined().is_some());
    // Back on, it asks the others for their lists, signed with the key.
    all_find(&[a, b, c]);
    c.exchange(None).await;
    assert_eq!(c.joined(), None);
}

#[tokio::test]
async fn switching_off_tells_the_others_first() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let view = a
        .assistant
        .set_satellite_group(SetSatelliteGroupRequest {
            on: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_view()
        .to_owned_message()
        .group
        .into_option()
        .unwrap();
    assert!(!view.on && !view.in_group);
    assert_eq!(a.joined(), None);
    assert_eq!(a.found().group, None);
    for sat in [b, c] {
        assert_eq!(sat.current(), macs(&[b, c]), "{}", sat.name);
    }

    // The last other member left alone ends the group too.
    b.group.set_switch(false).await.unwrap();
    assert_eq!((b.joined(), c.joined()), (None, None));
}

#[tokio::test]
async fn a_member_that_was_reset_never_makes_the_others_forget() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let id = a.joined().unwrap().id;
    // B was reset: in no group, refusing every call.
    b.service.forget_group(&id).await.unwrap();
    let mut last = Some(a.search());
    for _ in 0..4 {
        search(a, vec![b.found(), c.found()], &mut last).await;
    }
    assert_eq!(a.joined().unwrap().id, id);
    assert_eq!(a.current(), macs(&[a, b, c]));

    // Its refusals of a PutGroup don't either.
    a.remove(c).await.unwrap();
    assert!(a.joined().is_some());
}

#[tokio::test]
async fn a_member_leaves_once_every_other_member_answers_outside_the_group_twice() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let id = a.joined().unwrap().id;
    b.service.forget_group(&id).await.unwrap();

    let mut last = Some(a.search());
    // Once: not yet.
    search(a, vec![b.found()], &mut last).await;
    assert!(a.joined().is_some());
    // Searches that passed unseen start the count again.
    last = last.map(|l| l - 1);
    search(a, vec![b.found()], &mut last).await;
    assert!(a.joined().is_some());
    // Twice in a row: it leaves, and keeps its switch on.
    search(a, vec![b.found()], &mut last).await;
    assert_eq!(a.joined(), None);
    assert_eq!(a.found().group, Some(String::new()));
}

#[tokio::test]
async fn neither_the_record_nor_the_refusal_alone_ends_a_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let id = a.joined().unwrap().id;
    let mut last = Some(a.search());

    // A stale record that says B is in no group, while B answers in it.
    let mut stale = b.found();
    stale.group = Some(String::new());
    for _ in 0..3 {
        search(a, vec![stale.clone()], &mut last).await;
    }
    assert!(a.joined().is_some());

    // B refuses, but its record still names the group (resolved shows an
    // old one), or the search didn't hear it this time.
    b.service.forget_group(&id).await.unwrap();
    let mut old = b.found();
    old.group = Some(id.clone());
    for _ in 0..3 {
        search(a, vec![old.clone()], &mut last).await;
    }
    let mut missed = b.found();
    missed.missed = 1;
    for _ in 0..3 {
        search(a, vec![missed.clone()], &mut last).await;
    }
    // Not listed at all: unreachable, not gone.
    for _ in 0..3 {
        search(a, Vec::new(), &mut last).await;
    }
    assert_eq!(a.joined().unwrap().id, id);
}

#[tokio::test]
async fn two_newcomers_put_their_lists_to_each_other_without_looping() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch"]).await;
    let (a, b, c, d) = (&s[0], &s[1], &s[2], &s[3]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // C and D each joined from a member that hadn't heard of the other.
    let with = |sat: &Sat| {
        let mut members = group.members.clone();
        members.push(Member {
            key_hash: None,
            mac: sat.mac.clone(),
            name: sat.name.clone(),
            version: 1,
            removed: false,
        });
        Joined {
            members,
            ..group.clone()
        }
    };
    c.service
        .join_group(with(c), &c.mac, &c.name)
        .await
        .unwrap();
    d.service
        .join_group(with(d), &d.mac, &d.name)
        .await
        .unwrap();
    // Neither search lists the other yet: D calls C back at the address the
    // call came from, on the port it named.
    c.finds(&[]);
    d.finds(&[]);
    let put = |from: &Sat| {
        let list = PeerMemberList {
            sender: hello(from).sender,
            members: from.joined().unwrap().members.iter().map(to_wire).collect(),
            ..Default::default()
        };
        Sat::sealed(&from.joined().unwrap(), from, Rpc::PutGroup, &list)
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        d.peer_as(c).put_group(put(c)).await.unwrap();
        c.peer_as(d).put_group(put(d)).await.unwrap();
    })
    .await
    .expect("the calls ended");
    assert_eq!(c.current(), macs(&[a, b, c, d]));
    assert_eq!(d.current(), macs(&[a, b, c, d]));
}

#[tokio::test]
async fn a_caller_that_is_still_no_member_after_the_call_back_is_refused() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // C holds the key, but its own list says it was removed.
    let mut members = group.members.clone();
    members.push(Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 1,
        removed: false,
    });
    c.service
        .join_group(
            Joined {
                members,
                ..group.clone()
            },
            &c.mac,
            "Office",
        )
        .await
        .unwrap();
    // A removed C before C's Add reached it.
    let removed = Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 2,
        removed: true,
    };
    a.service
        .merge_members(&group.id, &[removed], &a.mac)
        .await
        .unwrap();
    let list = PeerMemberList {
        sender: hello(c).sender,
        ..Default::default()
    };
    let call = Sat::sealed(&group, c, Rpc::PutGroup, &list);
    let e = a.peer().put_group(call).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied, "{e}");
    assert_eq!(a.current(), macs(&[a, b]));
}

#[tokio::test]
async fn a_call_must_be_signed_with_the_key_for_this_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    let get = async |call: PeerEnvelope| b.peer().get_group(call).await.map(|_| ()).unwrap_err();

    // In no group.
    let stranger = Joined::start(
        Member {
            key_hash: None,
            mac: a.mac.clone(),
            name: "Hall".into(),
            version: 1,
            removed: false,
        },
        Member {
            key_hash: None,
            mac: b.mac.clone(),
            name: "Kitchen".into(),
            version: 1,
            removed: false,
        },
    )
    .unwrap();
    let e = get(Sat::sealed(&stranger, a, Rpc::GetGroup, &hello(a))).await;
    assert_eq!(e.code, ErrorCode::FailedPrecondition);
    assert_eq!(e.message.as_deref(), Some(NOT_IN_THIS_GROUP));

    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // Another group's id.
    let e = get(Sat::sealed(&stranger, a, Rpc::GetGroup, &hello(a))).await;
    assert_eq!(e.message.as_deref(), Some(NOT_IN_THIS_GROUP));
    // The right id, the wrong key.
    let forged = Joined {
        key: Key::new([7; 32]),
        ..group.clone()
    };
    let e = get(Sat::sealed(&forged, a, Rpc::GetGroup, &hello(a))).await;
    assert_eq!(e.code, ErrorCode::Unauthenticated, "{e}");
    // A tag made for another sender.
    let mut claimed = Sat::sealed(&group, a, Rpc::GetGroup, &hello(a));
    claimed.sender_mac = "02:00:00:00:00:99".into();
    assert_eq!(get(claimed).await.code, ErrorCode::Unauthenticated);

    // Signed right, from a MAC B doesn't know: a GetGroup needs only the
    // tag.
    let unknown = Sat::start(9, "Porch").await;
    let answer = b
        .peer_as(&unknown)
        .get_group(Sat::sealed(
            &group,
            &unknown,
            Rpc::GetGroup,
            &hello(&unknown),
        ))
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    // The answer is signed as B, for this answer only.
    let list: PeerMemberList =
        envelope::open(&group, Rpc::GetGroup.answer(), (&answer).into()).unwrap();
    assert!(same_mac(&answer.sender_mac, &b.mac));
    assert_eq!(list.members.len(), 2);
    assert!(
        envelope::open::<PeerMemberList>(&group, Rpc::PutGroup.call(), (&answer).into()).is_err()
    );
    // Replayed as a call, B's own signed answer is refused: its tag is for
    // an answer.
    let e = a.peer().put_group(answer).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Unauthenticated, "{e}");
    assert_eq!(a.current(), macs(&[a, b]));
}

/// A tool's result as `(text, is_error)`.
fn result(result: &PeerToolResult) -> (&str, bool) {
    (result.text.as_str(), result.is_error)
}

#[tokio::test]
async fn a_member_runs_a_tool_from_the_group_as_its_mcp_would() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();

    let volume = b
        .called(&group, a, "set_volume", r#"{"percent": 40}"#)
        .await;
    assert_eq!(result(&volume), ("The volume is 40%.", false));
    // The answer carries Kitchen's facts.
    assert_eq!(
        volume.sender.as_option().unwrap().web_port,
        u32::from(b.port)
    );
    let timer = b
        .called(&group, a, "set_timer", r#"{"seconds": 300, "name": "Tea"}"#)
        .await;
    assert_eq!(
        result(&timer),
        ("Timer \"Tea\" set for 5 minutes (id local-1).", false)
    );
    // No arguments are none.
    let stopped = b.called(&group, a, "cancel_request", "").await;
    assert_eq!(result(&stopped), ("Stopped.", false));
    // A tool that needs no Brain runs too.
    let stations = b.called(&group, a, "list_stations", "{}").await;
    assert!(!stations.is_error, "{}", stations.text);
    assert_eq!(
        b.brain.commands(),
        ["SetVolume(40)", "SetTimer(300)", "CancelForGroup"]
    );
    // Arguments are checked as /mcp checks them.
    let wrong = b
        .called(&group, a, "set_volume", r#"{"percent": "loud"}"#)
        .await;
    assert_eq!(result(&wrong), ("percent must be a whole number.", true));

    // Kitchen's own switch for a tool applies.
    b.switch_tool("set_volume", false).await;
    let off = b
        .called(&group, a, "set_volume", r#"{"percent": 10}"#)
        .await;
    assert_eq!(
        result(&off),
        ("The owner switched set_volume off under Assistant.", true)
    );
    assert_eq!(b.brain.commands().len(), 3);

    // Each call counts as one from the group.
    let text = b.counters.tool_calls_text();
    for line in [
        "pinna_tool_calls_total{tool=\"set_volume\",outcome=\"ok\",via=\"peer\"} 1",
        "pinna_tool_calls_total{tool=\"set_volume\",outcome=\"error\",via=\"peer\"} 2",
        "pinna_tool_calls_total{tool=\"cancel_request\",outcome=\"ok\",via=\"peer\"} 1",
    ] {
        assert!(text.lines().any(|l| l == line), "no {line:?} in\n{text}");
    }
}

#[tokio::test]
async fn a_member_refuses_a_call_with_a_signed_reason_in_the_owners_order() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let refused = async |tool: &str, arguments: &str| {
        let answer = b.called(&group, a, tool, arguments).await;
        assert!(answer.is_error, "{tool}: {}", answer.text);
        answer.text
    };
    let volume = r#"{"percent": 40}"#;

    // Everything wrong at once: Home Assistant's timers come first.
    b.status.send_modify(|s| s.mode = Mode::HomeAssistant);
    b.service.set_group_control(false).await.unwrap();
    assert_eq!(
        refused("set_timer", r#"{"seconds": 60}"#).await,
        "Timers on Kitchen are Home Assistant's: it is in Home Assistant mode."
    );
    b.status.send_modify(|s| s.mode = Mode::Standalone);
    assert_eq!(
        refused("set_volume", volume).await,
        "Control from the group is off on Kitchen."
    );
    b.service.set_group_control(true).await.unwrap();
    // Only the tools that act on the satellite.
    for tool in [
        "speak",
        "mute_microphone",
        "clear_notification",
        "switch_assistant",
        "send_message",
        "status",
        "time",
        "weather",
        "search_radio",
    ] {
        assert_eq!(
            refused(tool, "{}").await,
            format!("Kitchen doesn't run {tool} for another satellite.")
        );
    }
    assert_eq!(
        refused("made_up", "{}").await,
        "Kitchen doesn't run that tool for another satellite."
    );
    // A call is never passed on.
    for satellite in [r#""Office""#, r#""Kitchen""#, r#""""#, "null"] {
        assert_eq!(
            refused(
                "set_volume",
                &format!(r#"{{"percent": 40, "satellite": {satellite}}}"#)
            )
            .await,
            "Kitchen doesn't pass calls on to another satellite."
        );
    }
    assert_eq!(
        refused("set_volume", "{percent: 40").await,
        "The call's arguments aren't JSON."
    );
    assert!(b.brain.commands().is_empty(), "the Brain never saw them");
}

#[tokio::test]
async fn a_call_from_the_group_ends_after_the_members_limit_and_may_still_take_effect() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    b.brain.pause().await;

    let slow = b
        .called(&group, a, "set_volume", r#"{"percent": 40}"#)
        .await;

    assert_eq!(
        result(&slow),
        (
            "set_volume didn't finish within 0.3 seconds. It may still take effect.",
            true
        )
    );
    b.brain.reading.send_replace(true);
    for _ in 0..100 {
        if !b.brain.commands().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(b.brain.commands(), ["SetVolume(40)"]);
    let text = b.counters.tool_calls_text();
    let line = "pinna_tool_calls_total{tool=\"set_volume\",outcome=\"error\",via=\"peer\"} 1";
    assert!(text.lines().any(|l| l == line), "no {line:?} in\n{text}");
}

#[tokio::test]
async fn calls_from_the_group_share_the_busy_rule_of_mcp() {
    use tower::ServiceExt;

    let s = Sat::switched_on(&["Hall"]).await;
    let a = &s[0];
    let b = Sat::start_with(
        2,
        "Kitchen",
        Limits {
            run: Duration::from_secs(5),
            ..limits()
        },
    )
    .await;
    b.service.set_group_switch(true).await.unwrap();
    b.listen().await;
    grouped(&[a, &b]).await;
    let group = a.joined().unwrap();
    let volume = r#"{"percent": 40}"#;

    // Two calls to /mcp itself wait for the Brain: a call from the group is
    // a third one.
    let app = axum::Router::new().route(
        crate::mcp::ROUTE,
        crate::mcp::route(b.mcp.clone(), crate::web::Hosts::new(Some("pinna"), &[])),
    );
    let mcp_call = |id: u64| {
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": "set_volume", "arguments": {"percent": 40}},
        });
        let request = axum::http::Request::post(crate::mcp::ROUTE)
            .header(axum::http::header::HOST, "pinna.local")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let app = app.clone();
        tokio::spawn(async move { app.oneshot(request).await.unwrap().status() })
    };
    b.brain.pause().await;
    let free = b.brain.inputs.capacity();
    let waiting = [mcp_call(1), mcp_call(2)];
    while b.brain.inputs.capacity() > free - 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let busy = b.called(&group, a, "set_volume", volume).await;

    assert_eq!(result(&busy), (crate::tools::BUSY, true));
    b.brain.reading.send_replace(true);
    for call in waiting {
        assert_eq!(call.await.unwrap(), axum::http::StatusCode::OK);
    }
    assert_eq!(b.brain.commands(), ["SetVolume(40)", "SetVolume(40)"]);

    // And a call that would leave the Brain's queue too full.
    b.brain.pause().await;
    while b.brain.inputs.capacity() >= crate::tools::BRAIN_RESERVE {
        b.brain.inputs.try_send(Input::Privacy(false)).unwrap();
    }
    let full = b.called(&group, a, "set_volume", volume).await;
    assert_eq!(result(&full), (crate::tools::BUSY, true));
}

#[tokio::test]
async fn a_call_from_a_newcomer_runs_once_its_list_is_merged() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // B added C, but A hasn't heard of it yet.
    let mut members = group.members.clone();
    members.push(Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 1,
        removed: false,
    });
    c.service
        .join_group(
            Joined {
                members,
                ..group.clone()
            },
            &c.mac,
            "Office",
        )
        .await
        .unwrap();

    let volume = a
        .called(&group, c, "set_volume", r#"{"percent": 40}"#)
        .await;

    assert_eq!(result(&volume), ("The volume is 40%.", false));
    assert_eq!(a.current(), macs(&[a, b, c]));
}

/// A door to `port` on 127.0.0.1 that lets each connection through after
/// `delay`, as a satellite slow to answer.
async fn slow_door(port: u16, delay: Duration) -> u16 {
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = door.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut inbound, _)) = door.accept().await {
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let mut outbound = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            });
        }
    });
    at
}

#[tokio::test]
async fn a_call_from_a_newcomer_whose_list_is_slow_ends_inside_the_callers_limit() {
    // Hall runs a tool with 1.5 s; the caller waits 2 s.
    let caller = Duration::from_secs(2);
    let a = Sat::start_with(
        1,
        "Hall",
        Limits {
            run: Duration::from_millis(1500),
            ..limits()
        },
    )
    .await;
    let b = Sat::start(2, "Kitchen").await;
    let c = Sat::start(3, "Office").await;
    let d = Sat::start(4, "Porch").await;
    for sat in [&a, &b, &c, &d] {
        sat.service.set_group_switch(true).await.unwrap();
        sat.listen().await;
    }
    grouped(&[&a, &b]).await;
    let group = a.joined().unwrap();
    // Kitchen added Office and Porch, but Hall hasn't heard of them yet.
    for sat in [&c, &d] {
        let mut members = group.members.clone();
        members.push(Member {
            key_hash: None,
            mac: sat.mac.clone(),
            name: sat.name.clone(),
            version: 1,
            removed: false,
        });
        sat.service
            .join_group(
                Joined {
                    members,
                    ..group.clone()
                },
                &sat.mac,
                &sat.name,
            )
            .await
            .unwrap();
    }
    // Hall's call-back for the caller's list goes through a slow door.
    let ask = async |from: &Sat, delay: Duration| {
        let call = PeerToolCall {
            sender: MessageField::some(PeerSender {
                peer_port: slow_door(*from.peer_port.get().unwrap(), delay)
                    .await
                    .into(),
                mode: pinna_api::Mode::MODE_STANDALONE.into(),
                ..Default::default()
            }),
            tool: "set_volume".into(),
            arguments_json: r#"{"percent": 40}"#.into(),
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let answer = a
            .peer_as(from)
            .call(Sat::sealed(&group, from, Rpc::Call, &call))
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        let result: PeerToolResult =
            envelope::open(&group, Rpc::Call.answer(), (&answer).into()).unwrap();
        (result, started.elapsed())
    };

    // The list takes 0.8 s: the tool gets the rest of Hall's limit.
    a.brain.pause().await;
    let (slow, took) = ask(&c, Duration::from_millis(800)).await;
    assert!(took < caller, "{took:?}");
    assert!(slow.is_error, "{}", slow.text);
    assert!(
        slow.text.starts_with("set_volume didn't finish within 0.")
            && slow.text.ends_with(" seconds. It may still take effect."),
        "{}",
        slow.text
    );
    assert!(a.current().contains(&c.mac));
    a.brain.reading.send_replace(true);
    for _ in 0..100 {
        if !a.brain.commands().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(a.brain.commands(), ["SetVolume(40)"]);

    // The list takes longer than Hall's limit: the tool isn't run.
    let (late, took) = ask(&d, Duration::from_millis(1600)).await;
    assert!(took < caller, "{took:?}");
    assert_eq!(
        result(&late),
        (
            "Hall didn't run set_volume: checking that Porch is in the group took too long. \
             Try again.",
            true
        )
    );
    assert!(a.current().contains(&d.mac));
    assert_eq!(a.brain.commands(), ["SetVolume(40)"]);
}

#[tokio::test]
async fn a_call_from_no_member_or_not_signed_for_a_call_is_refused() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let call = |from: &Sat| PeerToolCall {
        sender: hello(from).sender,
        tool: "set_volume".into(),
        arguments_json: r#"{"percent": 40}"#.into(),
        ..Default::default()
    };
    // C holds the key, but A's list says it was removed.
    let mut members = group.members.clone();
    members.push(Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 1,
        removed: false,
    });
    c.service
        .join_group(
            Joined {
                members,
                ..group.clone()
            },
            &c.mac,
            "Office",
        )
        .await
        .unwrap();
    let removed = Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 2,
        removed: true,
    };
    a.service
        .merge_members(&group.id, &[removed], &a.mac)
        .await
        .unwrap();
    let e = a
        .peer_as(c)
        .call(Sat::sealed(&group, c, Rpc::Call, &call(c)))
        .await
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied, "{e}");

    let forged = Joined {
        key: Key::new([7; 32]),
        ..group.clone()
    };
    for sealed in [
        Sat::sealed(&forged, b, Rpc::Call, &call(b)),
        // Signed right, but for another call.
        Sat::sealed(&group, b, Rpc::Deliver, &call(b)),
    ] {
        let e = a.peer().call(sealed).await.map(|_| ()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unauthenticated, "{e}");
    }
    assert!(a.brain.commands().is_empty());
}

#[tokio::test]
async fn deliver_answers_signed_with_what_the_brain_did() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();

    let played = b.deliver(&group, a, "  dinner is ready.  ").await;
    assert_eq!(outcome(&played), (Outcome::OUTCOME_PLAYED, ""));
    // The answer carries B's facts; the Brain got the text trimmed, from
    // the sender as B's list names it.
    assert_eq!(
        played.sender.as_option().unwrap().web_port,
        u32::from(b.port)
    );
    assert_eq!(b.brain.took(), [("Hall".into(), "dinner is ready.".into())]);

    b.brain.answers(Some(Taken::Held));
    let held = b.deliver(&group, a, "call me.").await;
    assert_eq!(outcome(&held), (Outcome::OUTCOME_HELD, ""));
    // A signed call is heard like any other.
    assert_eq!(b.group.peer(&a.mac).unwrap().mode, Some(Mode::Standalone));
}

#[tokio::test]
async fn a_member_in_home_assistant_mode_takes_a_message_from_the_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    b.status.send_modify(|s| s.mode = Mode::HomeAssistant);

    let played = b.deliver(&group, a, "dinner is ready.").await;
    assert_eq!(outcome(&played), (Outcome::OUTCOME_PLAYED, ""));
    assert_eq!(b.brain.took(), [("Hall".into(), "dinner is ready.".into())]);

    // The same checks as in standalone mode.
    b.status
        .send_modify(|s| s.settings.group_messages = Some(false));
    let refused = b.deliver(&group, a, "call me.").await;
    assert_eq!(outcome(&refused).0, Outcome::OUTCOME_REFUSED);
    assert_eq!(b.brain.took().len(), 1);
}

#[tokio::test]
async fn a_member_in_home_assistant_mode_runs_a_control_call_for_the_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    b.status.send_modify(|s| s.mode = Mode::HomeAssistant);

    let volume = b
        .called(&group, a, "set_volume", r#"{"percent": 40}"#)
        .await;
    assert_eq!(result(&volume), ("The volume is 40%.", false));
    let stopped = b.called(&group, a, "cancel_request", "").await;
    assert_eq!(result(&stopped), ("Stopped.", false));
    assert_eq!(b.brain.commands(), ["SetVolume(40)", "CancelForGroup"]);

    // Control from the group still applies.
    b.service.set_group_control(false).await.unwrap();
    let off = b
        .called(&group, a, "set_volume", r#"{"percent": 10}"#)
        .await;
    assert_eq!(
        result(&off),
        ("Control from the group is off on Kitchen.", true)
    );
}

#[tokio::test]
async fn a_member_in_home_assistant_mode_refuses_the_timer_tools_from_the_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    b.status.send_modify(|s| s.mode = Mode::HomeAssistant);

    for (tool, arguments) in [
        ("set_timer", r#"{"seconds": 300}"#),
        ("list_timers", "{}"),
        ("cancel_timer", r#"{"timer": "Tea"}"#),
    ] {
        let answer = b.called(&group, a, tool, arguments).await;
        assert_eq!(
            result(&answer),
            (
                "Timers on Kitchen are Home Assistant's: it is in Home Assistant mode.",
                true
            ),
            "{tool}"
        );
    }
    assert!(b.brain.commands().is_empty());
}

#[tokio::test]
async fn deliver_refuses_with_a_signed_reason_in_the_owners_order() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let refused = async |text: &str| {
        let delivery = b.deliver(&group, a, text).await;
        let (outcome, reason) = outcome(&delivery);
        assert_eq!(outcome, Outcome::OUTCOME_REFUSED, "{reason}");
        reason.to_owned()
    };

    // Everything wrong at once: Group messages comes first.
    b.status.send_modify(|s| {
        s.settings.group_messages = Some(false);
        s.assist.slots.tts = false;
    });
    assert_eq!(
        refused("").await,
        "Kitchen has Group messages switched off."
    );
    b.status
        .send_modify(|s| s.settings.group_messages = Some(true));
    assert_eq!(
        refused("").await,
        "Kitchen can't say messages: its text-to-speech hasn't passed its check."
    );
    b.status.send_modify(|s| s.assist.slots.tts = true);
    assert_eq!(refused(" \n ").await, "The message is empty.");
    assert_eq!(
        refused(&"ä".repeat(501)).await,
        "A message is at most 500 characters."
    );
    assert!(b.brain.took().is_empty(), "the Brain never saw them");
    // 500 are fine.
    let fine = b.deliver(&group, a, &"ä".repeat(500)).await;
    assert_eq!(outcome(&fine).0, Outcome::OUTCOME_PLAYED);

    // A Brain that doesn't answer in time.
    b.brain.answers(None);
    assert_eq!(
        refused("call me.").await,
        "Kitchen didn't take the message in time. Try again in a moment."
    );
    // A Brain whose queue is nearly full: the message never waits for room.
    b.brain.answers(Some(Taken::Played));
    b.brain.reading.send_replace(false);
    while b.brain.inputs.capacity() >= crate::tools::BRAIN_RESERVE {
        b.brain.inputs.try_send(Input::Privacy(false)).unwrap();
        tokio::task::yield_now().await;
    }
    let took = b.brain.took().len();
    assert_eq!(
        refused("call me.").await,
        "Kitchen is busy. Try again in a moment."
    );
    b.brain.reading.send_replace(true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(b.brain.took().len(), took, "the busy one never queued");
    // And the Brain's own refusal comes back as it is.
    b.brain
        .answers(Some(Taken::Refused("Kitchen is resting.".into())));
    assert_eq!(refused("call me.").await, "Kitchen is resting.");
}

#[tokio::test]
async fn a_message_from_a_newcomer_is_taken_once_its_list_is_merged() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // B added C, but A hasn't heard of it yet.
    let mut members = group.members.clone();
    members.push(Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 1,
        removed: false,
    });
    c.service
        .join_group(
            Joined {
                members,
                ..group.clone()
            },
            &c.mac,
            "Office",
        )
        .await
        .unwrap();
    let delivery = a.deliver(&group, c, "dinner is ready.").await;
    assert_eq!(outcome(&delivery).0, Outcome::OUTCOME_PLAYED);
    assert_eq!(a.current(), macs(&[a, b, c]));
    assert_eq!(
        a.brain.took(),
        [("Office".into(), "dinner is ready.".into())]
    );
}

#[tokio::test]
async fn a_message_from_a_satellite_still_no_member_is_refused() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // C holds the key, but its own list says it was removed.
    let mut members = group.members.clone();
    members.push(Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 1,
        removed: false,
    });
    c.service
        .join_group(
            Joined {
                members,
                ..group.clone()
            },
            &c.mac,
            "Office",
        )
        .await
        .unwrap();
    let removed = Member {
        key_hash: None,
        mac: c.mac.clone(),
        name: "Office".into(),
        version: 2,
        removed: true,
    };
    a.service
        .merge_members(&group.id, &[removed], &a.mac)
        .await
        .unwrap();
    let message = PeerMessage {
        sender: hello(c).sender,
        text: "dinner is ready.".into(),
        ..Default::default()
    };
    let e = a
        .peer_as(c)
        .deliver(Sat::sealed(&group, c, Rpc::Deliver, &message))
        .await
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied, "{e}");
    assert!(a.brain.took().is_empty());
}

#[tokio::test]
async fn a_message_must_be_signed_with_the_key_for_a_message() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let message = PeerMessage {
        sender: hello(a).sender,
        text: "dinner is ready.".into(),
        ..Default::default()
    };
    let forged = Joined {
        key: Key::new([7; 32]),
        ..group.clone()
    };
    for call in [
        Sat::sealed(&forged, a, Rpc::Deliver, &message),
        // Signed right, but for another call.
        Sat::sealed(&group, a, Rpc::PutGroup, &message),
    ] {
        let e = b.peer().deliver(call).await.map(|_| ()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unauthenticated, "{e}");
    }
    assert!(b.brain.took().is_empty());
}

#[tokio::test]
async fn an_answer_from_another_satellite_counts_as_no_answer() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let group = a.joined().unwrap();
    // B is gone, and C took its address: C's signed answer is C's, not B's.
    b.service.forget_group(&group.id).await.unwrap();
    let mut moved = b.found();
    moved.peer_port = c.peer_port.get().copied();
    moved.group = Some(String::new());
    let mut last = Some(a.search());
    for _ in 0..3 {
        search(a, vec![moved.clone(), c.found()], &mut last).await;
    }
    assert_eq!(a.joined().unwrap().id, group.id);
    assert_eq!(a.current(), macs(&[a, b, c]));
    assert_eq!(a.group.peer(&b.mac).unwrap().outside, 0);
}

thread_local! {
    static CAPTURED: std::cell::RefCell<Option<Arc<Mutex<Vec<u8>>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Writes a log line into the buffer of the thread that logs it, if it has
/// one.
struct ThreadBuffer;

impl std::io::Write for ThreadBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        CAPTURED.with(|captured| {
            if let Some(lines) = &*captured.borrow() {
                lines.lock().unwrap().extend_from_slice(buf);
            }
        });
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every log line pinnad writes on this thread from now on. The subscriber
/// is the process's global one: tracing caches whether a log line is wanted
/// across threads, so a subscriber for one thread alone misses lines that
/// another test's thread reached first.
pub(crate) fn capture_logs() -> Arc<Mutex<Vec<u8>>> {
    static GLOBAL: std::sync::Once = std::sync::Once::new();
    GLOBAL.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter("pinnad=trace")
            .with_writer(|| ThreadBuffer)
            .with_ansi(false)
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
    });
    let lines = Arc::new(Mutex::new(Vec::new()));
    CAPTURED.with(|captured| *captured.borrow_mut() = Some(lines.clone()));
    lines
}

/// A message's text that must never show outside the message itself.
const SECRET_TEXT: &str = "the spare key is under the third flowerpot";

#[tokio::test]
async fn neither_the_key_nor_a_message_leaves_in_a_view_an_answer_or_a_log_line() {
    let captured = capture_logs();

    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    all_find(&[a, b, c]);
    let mut texts = vec![format!("{:?}", a.add(b).await.unwrap())];
    all_find(&[a, b, c]);
    texts.push(format!("{:?}", b.add(c).await.unwrap()));
    let group = a.joined().unwrap();
    let forms = [
        group.key.to_base64(),
        group
            .key
            .bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        format!("{:?}", group.key.bytes()),
    ];

    all_find(&[a, b, c]);
    for sat in [a, b, c] {
        sat.exchange(None).await;
        let view = sat.view().await;
        texts.push(format!("{view:?}"));
        texts.push(String::from_utf8_lossy(&view.encode_to_vec()).into_owned());
        texts.push(format!(
            "{:?}",
            sat.service.group_view(&sat.mac, &sat.group.seen(), |mac| {
                sat.group.answered_outside(mac)
            })
        ));
    }
    let answer = b
        .peer_as(a)
        .get_group(Sat::sealed(&group, a, Rpc::GetGroup, &hello(a)))
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    texts.push(format!("{answer:?}"));
    texts.push(String::from_utf8_lossy(&answer.encode_to_vec()).into_owned());
    // A message, taken and refused: its sender and length only.
    let played = b.deliver(&group, a, SECRET_TEXT).await;
    b.status
        .send_modify(|s| s.settings.group_messages = Some(false));
    let refused = b.deliver(&group, a, SECRET_TEXT).await;
    for answer in [played, refused] {
        texts.push(format!("{answer:?}"));
        texts.push(String::from_utf8_lossy(&answer.encode_to_vec()).into_owned());
    }
    // And through the brain's tool.
    let sent = send(a, json!({"to": "Kitchen", "text": SECRET_TEXT})).await;
    assert!(sent.text.starts_with("Kitchen: refused"), "{sent:?}");
    texts.push(format!("{sent:?}"));
    a.remove(c).await.unwrap();
    a.group.set_switch(false).await.unwrap();

    let logs = String::from_utf8_lossy(&captured.lock().unwrap()).into_owned();
    assert!(
        logs.contains("added Kitchen to the satellite group"),
        "{logs}"
    );
    assert!(
        logs.contains("a message from Hall, 42 characters, refused"),
        "{logs}"
    );
    assert!(
        logs.contains("a message, 42 characters. Kitchen: refused"),
        "{logs}"
    );
    texts.push(logs);
    for text in &texts {
        for form in &forms {
            assert!(!text.contains(form.as_str()), "{form} in {text}");
        }
        assert!(!text.contains("flowerpot"), "the message's text in {text}");
    }
    // The raw bytes neither.
    let answer_bytes = answer.encode_to_vec();
    assert!(
        !answer_bytes
            .windows(32)
            .any(|w| w == group.key.bytes().as_slice())
    );
}

#[tokio::test]
async fn send_message_is_offered_once_another_members_mode_is_known() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    assert!(!offered(a).await, "in no group");
    grouped(&[a, b]).await;
    // Kitchen's mode isn't known before its first signed answer.
    assert!(!offered(a).await);
    let out = send(a, json!({"to": "Kitchen", "text": "dinner is ready."})).await;
    assert_eq!(out, ToolOutput::error(NO_ONE));

    b.status.send_modify(|s| s.mode = Mode::HomeAssistant);
    a.exchange(None).await;
    assert_eq!(
        a.group.peer(&b.mac).unwrap().mode,
        Some(Mode::HomeAssistant)
    );
    assert!(offered(a).await, "a member in Home Assistant mode counts");

    b.status.send_modify(|s| s.mode = Mode::Standalone);
    a.exchange(None).await;
    assert!(offered(a).await);
    // Never on /mcp.
    let mcp = tools_on(a, Surface::Mcp);
    assert!(!mcp.specs().await.iter().any(|s| s.name == "send_message"));
    let out = mcp
        .call("send_message", json!({"to": "Kitchen", "text": "hi"}))
        .await;
    assert_eq!(out, ToolOutput::error("Unknown tool send_message."));
    assert!(b.brain.took().is_empty());
}

#[tokio::test]
async fn send_message_to_one_member_says_it_there() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    a.exchange(None).await;

    let out = send(a, json!({"to": " kitchen ", "text": " dinner is ready. "})).await;
    assert_eq!(out, ToolOutput::ok("Kitchen: played now."));
    assert_eq!(b.brain.took(), [("Hall".into(), "dinner is ready.".into())]);
    assert!(c.brain.took().is_empty());

    // Once the search no longer lists it, it isn't called.
    a.finds(&[c]);
    let out = send(a, json!({"to": "Kitchen", "text": "call me."})).await;
    assert_eq!(out, ToolOutput::ok("Kitchen: unreachable."));
    assert_eq!(b.brain.took().len(), 1);
}

#[tokio::test]
async fn send_message_to_all_says_what_each_member_did() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch", "Attic", "Cellar"]).await;
    let all: Vec<&Sat> = s.iter().collect();
    let (a, b, c, d, e, f) = (&s[0], &s[1], &s[2], &s[3], &s[4], &s[5]);
    grouped(&all).await;
    c.brain.answers(Some(Taken::Held));
    d.status
        .send_modify(|s| s.settings.group_messages = Some(false));
    e.status.send_modify(|s| s.mode = Mode::HomeAssistant);
    a.exchange(None).await;
    // The search lists Cellar without an address.
    let mut nowhere = f.found();
    nowhere.ipv4.clear();
    a.finds_as(vec![b.found(), c.found(), d.found(), e.found(), nowhere]);

    let out = send(a, json!({"to": "All", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::ok(
            "Kitchen: played now.\n\
             Office: held until it is free.\n\
             Porch: refused: Porch has Group messages switched off.\n\
             Attic: played now.\n\
             Cellar: unreachable."
        )
    );
    assert_eq!(b.brain.took().len(), 1);
    assert_eq!(c.brain.took().len(), 1);
    assert_eq!(e.brain.took().len(), 1, "Attic is in Home Assistant mode");
    for sat in [d, f] {
        assert!(sat.brain.took().is_empty(), "{}", sat.name);
    }
}

#[tokio::test]
async fn send_message_refuses_an_unknown_name_and_a_long_text() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    a.exchange(None).await;
    let out = send(a, json!({"to": "Garage", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::error(
            "No satellite of this one's group is named Garage. Its other members are Kitchen, \
             Office."
        )
    );
    let out = send(a, json!({"to": " hall ", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::error(
            "Hall is this satellite, and it can't send a message to itself. The other members \
             of its group are Kitchen, Office."
        )
    );
    let out = send(a, json!({"to": "Kitchen", "text": "a".repeat(501)})).await;
    assert_eq!(
        out,
        ToolOutput::error("The text to say is at most 500 characters.")
    );
    let out = send(a, json!({"to": "Kitchen"})).await;
    assert_eq!(out, ToolOutput::error("send_message needs text."));
    let out = send(a, json!({"to": " ", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::error("send_message needs to: a satellite's name, or all.")
    );
    assert!(b.brain.took().is_empty() && c.brain.took().is_empty());
}

#[tokio::test]
async fn send_message_names_two_members_that_share_a_name_by_host_name() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    // Office was renamed Kitchen, and the search heard it.
    let mut renamed = c.found();
    renamed.friendly_name = "Kitchen".into();
    a.finds_as(vec![b.found(), renamed]);
    a.exchange(None).await;
    let out = send(a, json!({"to": "Kitchen", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::error(
            "2 satellites of this one's group are named Kitchen: kitchen, office. Rename one \
             on its dashboard first."
        )
    );
    assert!(b.brain.took().is_empty() && c.brain.took().is_empty());
}

#[tokio::test]
async fn send_message_names_a_member_that_shares_this_ones_name_by_host_name() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.status.send_modify(|s| s.name = "hall".into());
    // Kitchen was renamed Hall, and the search heard it.
    let mut renamed = b.found();
    renamed.friendly_name = "Hall".into();
    a.finds_as(vec![renamed]);
    a.exchange(None).await;
    let out = send(a, json!({"to": "Hall", "text": "dinner is ready."})).await;
    assert_eq!(
        out,
        ToolOutput::error(
            "2 satellites of this one's group are named Hall: hall, kitchen. Rename one on its \
             dashboard first."
        )
    );
    assert!(b.brain.took().is_empty());
}

#[tokio::test]
async fn the_request_context_names_the_other_members_with_their_modes() {
    use pinna_assist::prompt::{GroupMember, MemberMode};

    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch"]).await;
    let all: Vec<&Sat> = s.iter().collect();
    let (a, c, d) = (&s[0], &s[2], &s[3]);
    assert!(crate::standalone::spawn::group_context(Some(&a.group)).is_empty());
    grouped(&all).await;
    // Kitchen and Office answered the news of Porch's Add; Porch only took
    // its Join, which is unsigned.
    c.status.send_modify(|s| s.mode = Mode::HomeAssistant);
    a.group.heard(
        &c.mac,
        &c.group.sender(),
        Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
    );
    assert_eq!(a.group.peer(&d.mac).and_then(|p| p.mode), None);
    let member = |name: &str, mode| GroupMember {
        name: name.into(),
        mode,
    };
    assert_eq!(
        crate::standalone::spawn::group_context(Some(&a.group)),
        [
            member("Kitchen", Some(MemberMode::Standalone)),
            member("Office", Some(MemberMode::HomeAssistant)),
            member("Porch", None),
        ]
    );
    assert!(crate::standalone::spawn::group_context(None).is_empty());
}

/// `sat`'s brain's tools with its owner's `switches`, over a queue the test
/// reads, and the counters they count in.
fn brain(sat: &Sat, switches: &[(&str, bool)]) -> (DeviceTools, mpsc::Receiver<Input>, Counters) {
    let (inputs, rx) = mpsc::channel(64);
    let counters = Counters::default();
    let mut live = AssistLive::empty();
    live.switches = switches
        .iter()
        .map(|&(name, on)| (name.to_owned(), on))
        .collect();
    let tools = DeviceTools::new(
        &ToolKit::new(counters.clone()).with_group(sat.group.clone()),
        inputs,
        sat.status.subscribe(),
        Arc::new(live),
        Surface::Run,
        Caller::Run(RunId(1)),
    );
    (tools, rx, counters)
}

/// The tools that act on the satellite, which another member runs.
const ON_THE_SATELLITE: [&str; 13] = [
    "set_volume",
    "change_volume",
    "set_reply_volume",
    "ring_light",
    "play_url",
    "pause_media",
    "resume_media",
    "stop_media",
    "play_station",
    "list_stations",
    "set_timer",
    "list_timers",
    "cancel_timer",
];

/// The specs on `tools`, by name.
async fn specs(tools: &DeviceTools) -> std::collections::BTreeMap<String, pinna_mcp::ToolSpec> {
    tools
        .specs()
        .await
        .into_iter()
        .map(|s| (s.name.clone(), s))
        .collect()
}

#[tokio::test]
async fn the_brain_names_another_member_only_in_a_group_and_mcp_stays_as_it_is() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    let mcp = async || serde_json::to_string(&tools_on(a, Surface::Mcp).specs().await).unwrap();
    let alone = mcp().await;
    let plain = specs(&tools_on(a, Surface::Run)).await;
    let takes_satellite = |specs: &std::collections::BTreeMap<String, pinna_mcp::ToolSpec>| {
        specs
            .values()
            // baby_monitor's satellite names the room it plays here, not a
            // member the call goes to (ADR 0046).
            .filter(|s| {
                s.name != "baby_monitor" && s.input_schema["properties"].get("satellite").is_some()
            })
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    assert!(takes_satellite(&plain).is_empty());
    assert!(!plain.contains_key("cancel_request"));

    grouped(&[a, b, c]).await;
    a.exchange(None).await;

    let in_group = specs(&tools_on(a, Surface::Run)).await;
    let mut expected: Vec<String> = ON_THE_SATELLITE
        .iter()
        .chain(&["cancel_request"])
        .map(|n| (*n).to_owned())
        .collect();
    expected.sort();
    assert_eq!(takes_satellite(&in_group), expected);
    for name in ON_THE_SATELLITE {
        let schema = &in_group[name].input_schema;
        // Optional, and the rest of the tool as it was.
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("satellite"))
        );
        let mut without = schema.clone();
        without["properties"]
            .as_object_mut()
            .unwrap()
            .remove("satellite");
        assert_eq!(without, plain[name].input_schema, "{name}");
        assert_eq!(in_group[name].description, plain[name].description);
    }
    let cancel = &in_group["cancel_request"];
    assert_eq!(cancel.input_schema["required"], json!(["satellite"]));
    assert!(
        cancel.description.contains("another satellite"),
        "{cancel:?}"
    );
    // One tool per action, whatever the number of members: the brain's
    // limit of 64 holds.
    let mut names: Vec<&String> = in_group.keys().collect();
    names.retain(|n| !plain.contains_key(*n));
    assert_eq!(
        names,
        [
            "baby_monitor",
            "cancel_request",
            "send_message",
            "start_call"
        ]
    );

    // /mcp's tools are byte for byte what they were, in or out of a group.
    assert_eq!(mcp().await, alone);
    assert!(!alone.contains(r#""satellite""#), "{alone}");

    // Members in Home Assistant mode count: the brain has the same tools.
    for sat in [b, c] {
        sat.status.send_modify(|s| s.mode = Mode::HomeAssistant);
    }
    a.exchange(None).await;
    assert_eq!(specs(&tools_on(a, Surface::Run)).await, in_group);
    assert_eq!(mcp().await, alone);
}

#[tokio::test]
async fn a_tool_switched_off_here_is_offered_for_no_satellite() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.exchange(None).await;
    let (tools, mut rx, _) = brain(a, &[("set_volume", false), ("cancel_request", false)]);

    let offered = specs(&tools).await;
    assert!(!offered.contains_key("set_volume"));
    assert!(!offered.contains_key("cancel_request"));
    assert!(offered.contains_key("change_volume"));

    for (tool, args) in [
        ("set_volume", json!({"percent": 40, "satellite": "Kitchen"})),
        ("set_volume", json!({"percent": 40})),
        ("cancel_request", json!({"satellite": "Kitchen"})),
    ] {
        assert_eq!(
            tools.call(tool, args).await,
            ToolOutput::error(format!("The owner switched {tool} off under Assistant."))
        );
    }
    assert!(b.brain.commands().is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn the_brain_runs_a_tool_on_the_member_it_names() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    a.exchange(None).await;
    let (tools, mut rx, counters) = brain(a, &[]);

    let out = tools
        .call(
            "set_volume",
            json!({"percent": 40, "satellite": " kitchen "}),
        )
        .await;
    assert_eq!(out, ToolOutput::ok("Kitchen: The volume is 40%."));
    // A timer set there rings there.
    let out = tools
        .call(
            "set_timer",
            json!({"seconds": 300, "name": "Tea", "satellite": "Kitchen"}),
        )
        .await;
    assert_eq!(
        out,
        ToolOutput::ok("Kitchen: Timer \"Tea\" set for 5 minutes (id local-1).")
    );
    let out = tools
        .call("cancel_request", json!({"satellite": "Kitchen"}))
        .await;
    assert_eq!(out, ToolOutput::ok("Kitchen: Stopped."));
    // The member got the calls without `satellite`, or it would have
    // refused them.
    assert_eq!(
        b.brain.commands(),
        ["SetVolume(40)", "SetTimer(300)", "CancelForGroup"]
    );
    assert!(c.brain.commands().is_empty());
    assert!(rx.try_recv().is_err(), "nothing ran here");
    // The member's refusal and errors come back as errors.
    b.service.set_group_control(false).await.unwrap();
    let out = tools
        .call("stop_media", json!({"satellite": "Kitchen"}))
        .await;
    assert_eq!(
        out,
        ToolOutput::error("Kitchen: Control from the group is off on Kitchen.")
    );
    // Each counts here as the brain's call, and there as the group's.
    let line = "pinna_tool_calls_total{tool=\"set_volume\",outcome=\"ok\",via=\"brain\"} 1";
    let text = counters.tool_calls_text();
    assert!(text.lines().any(|l| l == line), "no {line:?} in\n{text}");
    let line = "pinna_tool_calls_total{tool=\"set_volume\",outcome=\"ok\",via=\"peer\"} 1";
    let text = b.counters.tool_calls_text();
    assert!(text.lines().any(|l| l == line), "no {line:?} in\n{text}");
}

#[tokio::test]
async fn no_satellite_or_this_ones_name_runs_the_tool_here() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.exchange(None).await;
    let (tools, mut rx, _) = brain(a, &[]);

    for satellite in [json!(null), json!(""), json!(" hall "), json!("HALL")] {
        let call = tools.call(
            "set_volume",
            json!({"percent": 30, "satellite": satellite.clone()}),
        );
        let answer = async {
            match rx.recv().await.unwrap() {
                Input::RunTool {
                    cmd: ApiCommand::SetVolume(30, reply),
                    ..
                } => reply
                    .send(Ok(Snapshot {
                        volume: 30,
                        ..Snapshot::default()
                    }))
                    .unwrap(),
                other => panic!("unexpected input {other:?}"),
            }
        };
        let (out, ()) = tokio::join!(call, answer);
        assert_eq!(out, ToolOutput::ok("The volume is 30%."), "{satellite}");
    }
    assert!(b.brain.commands().is_empty());

    // cancel_request is for another member only.
    assert_eq!(
        tools.call("cancel_request", json!({})).await,
        ToolOutput::error("cancel_request needs satellite.")
    );
    assert_eq!(
        tools
            .call("cancel_request", json!({"satellite": "Hall"}))
            .await,
        ToolOutput::error(
            "cancel_request acts on another satellite of the group, not this one. Its other \
             members are Kitchen."
        )
    );
    assert!(rx.try_recv().is_err());
    assert!(b.brain.commands().is_empty());
}

#[tokio::test]
async fn a_run_whose_tools_named_members_still_takes_satellite_once_the_group_is_gone() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.exchange(None).await;
    let (tools, mut rx, _) = brain(a, &[]);
    let offered = specs(&tools).await;
    assert!(offered["set_volume"].input_schema["properties"]["satellite"].is_object());
    assert!(offered.contains_key("cancel_request"));
    // /mcp's tools never take it.
    assert_eq!(
        tools_on(a, Surface::Mcp)
            .call("set_volume", json!({"percent": 30, "satellite": "Hall"}))
            .await,
        ToolOutput::error("set_volume has no argument satellite.")
    );

    // No name, or this satellite's, runs here, also once the group is gone.
    let id = a.joined().unwrap().id;
    for gone in [false, true] {
        if gone {
            a.service.forget_group(&id).await.unwrap();
        }
        for satellite in [json!(null), json!(""), json!("Hall")] {
            let call = tools.call(
                "set_volume",
                json!({"percent": 30, "satellite": satellite.clone()}),
            );
            let answer = async {
                match rx.recv().await.unwrap() {
                    Input::RunTool {
                        cmd: ApiCommand::SetVolume(30, reply),
                        ..
                    } => reply
                        .send(Ok(Snapshot {
                            volume: 30,
                            ..Snapshot::default()
                        }))
                        .unwrap(),
                    other => panic!("unexpected input {other:?}"),
                }
            };
            let (out, ()) = tokio::join!(call, answer);
            assert_eq!(out, ToolOutput::ok("The volume is 30%."), "{satellite}");
        }
    }
    for (tool, args) in [
        ("set_volume", json!({"percent": 30, "satellite": "Kitchen"})),
        ("cancel_request", json!({"satellite": "Kitchen"})),
        ("cancel_request", json!({"satellite": "Hall"})),
        ("cancel_request", json!({})),
    ] {
        assert_eq!(
            tools.call(tool, args).await,
            ToolOutput::error("This satellite is in no satellite group now."),
            "{tool}"
        );
    }
    assert!(rx.try_recv().is_err());
    assert!(b.brain.commands().is_empty());
}

#[tokio::test]
async fn the_brain_is_told_why_a_member_isnt_called() {
    let captured = capture_logs();
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office", "Porch"]).await;
    let (a, b, c, d) = (&s[0], &s[1], &s[2], &s[3]);
    grouped(&[a, b, c, d]).await;
    a.exchange(None).await;
    // The search lists Porch no more.
    a.finds(&[b, c]);
    let (tools, mut rx, _) = brain(a, &[]);
    let refused = async |args: Value| {
        let out = tools.call("set_volume", args).await;
        assert!(out.is_error, "{out:?}");
        out.text
    };

    assert_eq!(
        refused(json!({"percent": 40, "satellite": "Garage"})).await,
        "No satellite of this one's group is named Garage. Its other members are Kitchen, \
         Office, Porch."
    );
    assert_eq!(
        refused(json!({"percent": 40, "satellite": "all"})).await,
        "set_volume acts on one satellite at a time. Call it once for each of Kitchen, \
         Office, Porch."
    );
    assert_eq!(
        refused(json!({"percent": 40, "satellite": 2})).await,
        "satellite must be text."
    );
    assert_eq!(
        refused(json!({"percent": "loud", "satellite": "Kitchen"})).await,
        "percent must be a whole number."
    );
    assert_eq!(
        refused(json!({"percent": 40, "satellite": "Porch"})).await,
        "Porch is unreachable."
    );
    // The search lists Porch again, with no address.
    let mut porch = d.found();
    porch.ipv4.clear();
    porch.ipv6.clear();
    a.finds_as(vec![b.found(), c.found(), porch]);
    assert_eq!(
        refused(json!({"percent": 40, "satellite": "Porch"})).await,
        "Porch is unreachable."
    );
    // Neither time was Porch called: a failed call logs why.
    let logs = String::from_utf8_lossy(&captured.lock().unwrap()).into_owned();
    assert!(!logs.contains("running a tool on Porch"), "{logs}");
    // Kitchen's Satellite group went off without Hall hearing of it.
    b.service.set_group_switch(false).await.unwrap();
    assert_eq!(
        refused(json!({"percent": 40, "satellite": "Kitchen"})).await,
        format!("Kitchen: refused: {NOT_IN_THIS_GROUP}")
    );
    for sat in [b, c, d] {
        assert!(sat.brain.commands().is_empty(), "{} was called", sat.name);
    }
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn two_satellites_that_share_this_ones_name_are_named_by_host_name() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.status.send_modify(|s| s.name = "hall".into());
    // Kitchen was renamed Hall, and the search heard it.
    let mut renamed = b.found();
    renamed.friendly_name = "Hall".into();
    a.finds_as(vec![renamed]);
    a.exchange(None).await;
    let (tools, mut rx, _) = brain(a, &[]);

    let out = tools
        .call("set_volume", json!({"percent": 40, "satellite": "Hall"}))
        .await;

    assert_eq!(
        out,
        ToolOutput::error(
            "2 satellites of this one's group are named Hall: hall, kitchen. Rename one on its \
             dashboard first."
        )
    );
    assert!(rx.try_recv().is_err());
    assert!(b.brain.commands().is_empty());
}

#[tokio::test]
async fn a_member_that_doesnt_answer_in_time_may_still_do_it() {
    let a = Sat::start_with(
        1,
        "Hall",
        Limits {
            call: Duration::from_millis(500),
            ..limits()
        },
    )
    .await;
    let b = Sat::start(2, "Kitchen").await;
    for sat in [&a, &b] {
        sat.service.set_group_switch(true).await.unwrap();
        sat.listen().await;
    }
    grouped(&[&a, &b]).await;
    a.exchange(None).await;
    // Porch takes the connection and never answers.
    let hung = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = hung.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = hung.accept().await {
            held.push(stream);
        }
    });
    let porch = "02:00:00:00:00:09";
    let id = a.joined().unwrap().id;
    let entry = Member {
        key_hash: None,
        mac: porch.into(),
        name: "Porch".into(),
        version: 1,
        removed: false,
    };
    a.service
        .merge_members(&id, &[entry], &a.mac)
        .await
        .unwrap();
    let found = Found {
        name: "porch".into(),
        host: "porch".into(),
        friendly_name: "Porch".into(),
        mac: porch.into(),
        web_port: port,
        group: Some(id),
        ..b.found()
    };
    a.finds_as(vec![b.found(), found]);
    let (tools, _rx, _) = brain(&a, &[]);

    let started = std::time::Instant::now();
    let out = tools
        .call("set_volume", json!({"percent": 40, "satellite": "Porch"}))
        .await;

    assert_eq!(out, ToolOutput::error("Porch is unreachable."));
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// The members of `sat`'s view by name, with what it knows of their
/// passwords.
async fn passwords(sat: &Sat) -> Vec<(String, Option<bool>)> {
    sat.view()
        .await
        .members
        .into_iter()
        .map(|m| (m.name, m.has_password))
        .collect()
}

#[tokio::test]
async fn with_a_password_a_join_needs_the_window_the_owner_opens() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    all_find(&[a, b]);
    b.auth.set_password_for_test("correct horse").await;

    // The switch alone is not consent any more, and the refusal reaches the
    // dashboard that adds it as it is worded.
    let e = a.add(b).await.unwrap_err();
    let sentence = "This satellite has a dashboard password. On its dashboard, open Satellite group \
         and choose Allow adding to a group, then add it again.";
    assert_eq!(e.message.as_deref(), Some(sentence));
    assert_eq!(b.joined(), None);
    assert_eq!(a.joined(), None);

    b.auth.allow_group_join().unwrap();
    a.add(b).await.unwrap();
    assert_eq!(b.current(), macs(&[a, b]));
}

#[tokio::test]
async fn without_a_password_the_switch_is_consent_to_a_join() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    all_find(&[a, b]);
    // A password on the satellite that adds changes nothing for the one added.
    a.auth.set_password_for_test("correct horse").await;
    a.add(b).await.unwrap();
    assert_eq!(b.current(), macs(&[a, b]));
}

#[tokio::test]
async fn a_satellite_with_a_password_refuses_messages_and_calls_from_one_without() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    b.auth.set_password_for_test("correct horse").await;
    let sentence = "Kitchen has a dashboard password and this satellite doesn't. \
         Set one on this satellite first.";

    let delivery = b.deliver(&group, a, "dinner is ready.").await;
    assert_eq!(outcome(&delivery), (Outcome::OUTCOME_REFUSED, sentence));
    let result = b
        .called(&group, a, "set_volume", r#"{"percent": 40}"#)
        .await;
    assert!(result.is_error);
    assert_eq!(result.text, sentence);
    assert!(b.brain.took().is_empty() && b.brain.commands().is_empty());

    // Once the caller has one too, both go through.
    a.auth.set_password_for_test("another horse").await;
    let delivery = b.deliver(&group, a, "dinner is ready.").await;
    assert_eq!(outcome(&delivery), (Outcome::OUTCOME_PLAYED, ""));
    let result = b
        .called(&group, a, "set_volume", r#"{"percent": 40}"#)
        .await;
    assert!(!result.is_error, "{}", result.text);
}

#[tokio::test]
async fn a_member_that_sends_no_password_fact_counts_as_without_one() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    // A has a password, but an older Pinna doesn't say so.
    a.auth.set_password_for_test("correct horse").await;
    b.auth.set_password_for_test("another horse").await;
    let message = PeerMessage {
        sender: MessageField::some(PeerSender {
            web_port: a.port.into(),
            peer_port: a.group.sender().peer_port,
            mode: pinna_api::Mode::MODE_STANDALONE.into(),
            ..Default::default()
        }),
        text: "dinner is ready.".into(),
        ..Default::default()
    };
    let answer = b
        .peer_as(a)
        .deliver(Sat::sealed(&group, a, Rpc::Deliver, &message))
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    let delivery: PeerDelivery =
        envelope::open(&group, Rpc::Deliver.answer(), (&answer).into()).unwrap();
    assert_eq!(outcome(&delivery).0, Outcome::OUTCOME_REFUSED);
}

#[tokio::test]
async fn the_member_list_marks_the_members_without_a_password() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    // It says nothing of itself.
    assert_eq!(passwords(a).await[0], ("Hall".into(), None));
    b.auth.set_password_for_test("correct horse").await;
    let mut last = None;
    search(a, vec![b.found(), c.found()], &mut last).await;
    assert_eq!(
        passwords(a).await,
        [
            ("Hall".into(), None),
            ("Kitchen".into(), Some(true)),
            ("Office".into(), Some(false))
        ]
    );
}

#[tokio::test]
async fn the_list_of_satellites_marks_the_members_of_this_satellites_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    // Kitchen calls Hall, signed: Hall now knows where Kitchen is.
    b.exchange(None).await;
    // Two announcements that copy Kitchen's MAC: one from another address,
    // one with a dashboard address of its own, which the key can't vouch for.
    let elsewhere = Found {
        friendly_name: "Kitchen elsewhere".into(),
        ipv4: vec![Ipv4Addr::new(192, 0, 2, 7)],
        ..b.found()
    };
    let proxied = Found {
        friendly_name: "Kitchen proxied".into(),
        url: "https://kitchen.example.com/".into(),
        ..b.found()
    };
    a.finds_as(vec![b.found(), c.found(), elsewhere, proxied]);
    let info = crate::api::Info {
        version: "0.4.0".into(),
        mac: a.mac.clone(),
        time_zones: Arc::new(Vec::new()),
        audio_backend: "none".into(),
        led_backend: "none".into(),
        model: "echo-dot-2".into(),
        virtual_device: false,
        last_boot: crate::boot::LastBoot::cold(),
        key_from_image: false,
    };
    let api = crate::api::DeviceApi::new(info, a.status.subscribe(), a.brain.inputs.clone())
        .with_satellites(a.group.satellites())
        .with_group(a.group.clone());
    let addr = crate::api::start(Arc::new(api), "127.0.0.1:0")
        .await
        .unwrap();
    let client = pinna_api::DeviceServiceClient::new(
        HttpClient::plaintext(),
        ClientConfig::new(format!("http://{addr}").parse().unwrap()),
    );
    let list = client
        .list_satellites(pinna_api::ListSatellitesRequest::default())
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    let marks: Vec<(&str, bool)> = list
        .satellites
        .iter()
        .map(|sat| (sat.friendly_name.as_str(), sat.group_member))
        .collect();
    // The key confirms a member at the address its signed call came from;
    // a satellite only the network announced is not one, even when it is in
    // no group or carries a member's MAC.
    assert_eq!(
        marks,
        [
            ("Kitchen", true),
            ("Office", false),
            ("Kitchen elsewhere", false),
            ("Kitchen proxied", false)
        ]
    );
}

/// A member's entry that holds a key hash other than the one it shows is
/// unreachable: the handshake is refused, and nothing reaches the member
/// (ADR 0041).
#[tokio::test]
async fn a_member_with_another_key_is_unreachable() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let wrong = Member {
        key_hash: Some([9; 32]),
        mac: b.mac.clone(),
        name: "Kitchen".into(),
        version: 9,
        removed: false,
    };
    a.service
        .merge_members(&group.id, &[wrong], &a.mac)
        .await
        .unwrap();
    let group = a.joined().unwrap();
    let failed = a
        .group
        .call(
            &super::client::To::heard(&b.found()),
            &group,
            &b.mac,
            "set_volume",
            "{}",
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(failed, super::client::Failed::Unreachable(_)),
        "{failed}"
    );
}

/// A call that shows a key other than the sender's entry holds is refused,
/// unsigned, with the sentence that names the member (ADR 0041).
#[tokio::test]
async fn the_server_refuses_a_key_that_is_not_the_senders() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let e = a
        .peer_as(c)
        .get_group(Sat::sealed(&group, b, Rpc::GetGroup, &hello(b)))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Unauthenticated, "{e}");
    assert_eq!(
        e.message.as_deref(),
        Some("This satellite doesn't know that key for Kitchen.")
    );
}

/// The key is checked before anything of the call is read: a call with
/// another key is refused for its key even when its body is garbage
/// (ADR 0041).
#[tokio::test]
async fn the_key_is_checked_before_the_call_is_read() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let mut garbled = Sat::sealed(&group, b, Rpc::GetGroup, &hello(b));
    garbled.body = vec![0xff; 4];
    let e = a.peer_as(c).get_group(garbled).await.unwrap_err();
    assert_eq!(
        e.message.as_deref(),
        Some("This satellite doesn't know that key for Kitchen.")
    );
}

/// An entry without a key hash is pinned by the signed answer to its
/// `GetGroup`, at a higher version (ADR 0041).
#[tokio::test]
async fn an_answer_to_a_get_group_pins_a_member_without_a_key() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let group = a.joined().unwrap();
    let mut unpinned = group
        .members
        .iter()
        .find(|m| m.mac == b.mac)
        .unwrap()
        .clone();
    unpinned.key_hash = None;
    unpinned.version += 1;
    a.service
        .merge_members(&group.id, &[unpinned], &a.mac)
        .await
        .unwrap();
    a.finds(&[b, c]);
    a.exchange(None).await;
    let entry = a
        .joined()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.mac == b.mac)
        .unwrap();
    assert_eq!(entry.key_hash, Some(b.identity().key_hash()));
}

/// A removed entry is never pinned, even by a signed answer (ADR 0041).
#[tokio::test]
async fn a_removed_member_is_never_pinned() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    let group = a.joined().unwrap();
    let mut removed = group
        .members
        .iter()
        .find(|m| m.mac == b.mac)
        .unwrap()
        .clone();
    removed.key_hash = None;
    removed.removed = true;
    removed.version += 1;
    a.service
        .merge_members(&group.id, &[removed], &a.mac)
        .await
        .unwrap();
    a.finds(&[b, c]);
    a.exchange(None).await;
    let entry = a
        .joined()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.mac == b.mac)
        .unwrap();
    assert!(entry.removed);
    assert_eq!(entry.key_hash, None);
}

#[tokio::test]
async fn the_minutes_exchange_brings_a_note_from_one_member_to_the_others() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    for sat in [a, b, c] {
        sat.with_notes().await;
    }
    // Kept without a push, so only the minute's exchange can carry it.
    a.group
        .notes()
        .unwrap()
        .merge(note(&a.mac, 3, "the key is in the blue pot", 1))
        .await
        .unwrap();
    all_find(&[a, b, c]);
    b.exchange(None).await;
    c.exchange(None).await;
    for sat in [a, b, c] {
        assert!(
            sat.notes().notes.contains_key(&key(&a.mac, 3)),
            "{}",
            sat.name
        );
    }
}

#[tokio::test]
async fn a_change_is_pushed_at_once_to_a_reachable_member() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.with_notes().await;
    b.with_notes().await;
    // A learns from B's answer that it shares notes.
    all_find(&[a, b]);
    a.exchange(None).await;
    assert!(a.group.peer(&b.mac).unwrap().share_notes);
    a.save(3, "the key is in the blue pot", 1).await;
    arrives(|| !b.notes().notes.is_empty()).await;
    assert_eq!(
        b.notes().notes.keys().collect::<Vec<_>>(),
        vec![&key(&a.mac, 3)]
    );
}

#[tokio::test]
async fn a_removal_reaches_a_member_that_was_off_and_its_stale_copy_does_not_bring_it_back() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    for sat in [a, b, c] {
        sat.with_notes().await;
    }
    all_find(&[a, b, c]);
    a.exchange(None).await;
    a.save(3, "the key is in the blue pot", 1).await;
    arrives(|| b.notes().notes.len() == 1 && c.notes().notes.len() == 1).await;
    // C is off while A removes the note: A's search doesn't list it, so
    // the push skips it.
    a.finds(&[b]);
    a.remove_note(3).await;
    arrives(|| b.notes().notes.is_empty()).await;
    assert_eq!(c.notes().notes.len(), 1, "C was off and still holds it");

    // Back on, B asks C and gets the note back in C's answer: B already has
    // the removal, so the note stays out.
    all_find(&[a, b, c]);
    b.exchange(None).await;
    assert!(b.notes().notes.is_empty());
    // C takes the removal from the members, and its copy goes.
    c.exchange(None).await;
    assert!(c.notes().notes.is_empty());
    assert!(c.notes().removed.contains(&key(&a.mac, 3)));
}

#[tokio::test]
async fn the_view_says_which_members_share_notes_from_their_signed_answers() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    b.with_notes().await;
    all_find(&[a, b, c]);
    a.exchange(None).await;
    let view = a.view().await;
    let shares = |name: &str| {
        view.members
            .iter()
            .find(|m| m.name == name)
            .unwrap()
            .shares_notes
    };
    assert_eq!(shares("Kitchen"), Some(true));
    assert_eq!(shares("Office"), Some(false));
    // This satellite's own switch is on the page already.
    assert_eq!(shares("Hall"), None);
}

#[tokio::test]
async fn a_member_with_share_notes_off_refuses_both_calls_and_is_not_called() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.with_notes().await;
    b.with_notes().await;
    b.group.set_share_notes(false).await.unwrap();
    // A's exchange hears from B that its switch is off.
    all_find(&[a, b]);
    a.exchange(None).await;
    assert!(!a.group.peer(&b.mac).unwrap().share_notes);

    a.save(3, "the key is in the blue pot", 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(b.notes().notes.is_empty());

    let joined = a.joined().unwrap();
    let found = b.found();
    let limit = limits().exchange;
    match a
        .group
        .get_notes(&To::heard(&found), &joined, &b.mac, limit)
        .await
    {
        Err(Failed::Refused(e)) => {
            assert_eq!(e.code, ErrorCode::FailedPrecondition);
            assert_eq!(
                e.message.as_deref(),
                Some("Share notes in the group is off on this satellite.")
            );
        }
        _ => panic!("GetNotes wasn't refused"),
    }
    let change = note(&a.mac, 4, "the bins go out on Monday", 1);
    match a
        .group
        .put_notes(&To::heard(&found), &joined, &b.mac, &change, limit)
        .await
    {
        Err(Failed::Refused(e)) => assert_eq!(e.code, ErrorCode::FailedPrecondition),
        _ => panic!("PutNotes wasn't refused"),
    }
    assert!(b.notes().notes.is_empty());
}

#[tokio::test]
async fn a_member_without_a_store_answers_unimplemented_and_the_exchange_carries_on() {
    let s = Sat::switched_on(&["Hall", "Kitchen", "Office"]).await;
    let (a, b, c) = (&s[0], &s[1], &s[2]);
    grouped(&[a, b, c]).await;
    // B keeps no store, though its switch is on, so A calls it.
    a.with_notes().await;
    c.with_notes().await;
    b.group.set_share_notes(true).await.unwrap();
    c.group
        .notes()
        .unwrap()
        .merge(note(&c.mac, 2, "the bins go out on Monday", 1))
        .await
        .unwrap();
    all_find(&[a, b, c]);
    a.exchange(None).await;
    assert!(a.notes().notes.contains_key(&key(&c.mac, 2)));
    assert_eq!(a.current(), macs(&[a, b, c]));

    let answer = a
        .group
        .get_notes(
            &To::heard(&b.found()),
            &a.joined().unwrap(),
            &b.mac,
            limits().exchange,
        )
        .await;
    match answer {
        Err(Failed::Refused(e)) => assert_eq!(e.code, ErrorCode::Unimplemented),
        _ => panic!("GetNotes wasn't refused by the member without a store"),
    }
}

#[tokio::test]
async fn leaving_the_group_drops_the_notes_received_from_others_and_keeps_its_own() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.with_notes().await;
    b.with_notes().await;
    a.group
        .notes()
        .unwrap()
        .merge(note(&a.mac, 1, "the key is in the blue pot", 1))
        .await
        .unwrap();
    b.group
        .notes()
        .unwrap()
        .merge(note(&b.mac, 1, "the bins go out on Monday", 1))
        .await
        .unwrap();
    all_find(&[a, b]);
    b.exchange(None).await;
    a.exchange(None).await;
    assert_eq!(a.notes().notes.len(), 2);
    assert_eq!(b.notes().notes.len(), 2);

    // Sharing off drops what B received, and keeps what it saved.
    b.group.set_share_notes(false).await.unwrap();
    assert_eq!(
        b.notes().notes.keys().collect::<Vec<_>>(),
        vec![&key(&b.mac, 1)]
    );

    // Leaving drops what A received, and keeps what it saved.
    a.group.set_switch(false).await.unwrap();
    assert_eq!(
        a.notes().notes.keys().collect::<Vec<_>>(),
        vec![&key(&a.mac, 1)]
    );
}

#[tokio::test]
async fn the_last_member_keeps_every_note_and_the_removed_one_only_its_own() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.with_notes().await;
    b.with_notes().await;
    a.group
        .notes()
        .unwrap()
        .merge(note(&a.mac, 1, "the key is in the blue pot", 1))
        .await
        .unwrap();
    b.group
        .notes()
        .unwrap()
        .merge(note(&b.mac, 1, "the bins go out on Monday", 1))
        .await
        .unwrap();
    all_find(&[a, b]);
    b.exchange(None).await;
    a.exchange(None).await;
    assert_eq!(a.notes().notes.len(), 2);

    // Removing the other satellite of a pair ends the group. The one left
    // didn't leave: it keeps the notes, so a replacement gets them again.
    let view = a.remove(b).await.unwrap();
    assert!(!view.in_group);
    assert_eq!(a.notes().notes.len(), 2);
    // The removed one was taken out: it keeps only what it saved.
    assert_eq!(b.joined(), None);
    assert_eq!(
        b.notes().notes.keys().collect::<Vec<_>>(),
        vec![&key(&b.mac, 1)]
    );
}

#[tokio::test]
async fn equal_digests_answer_with_no_notes() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.with_notes().await;
    b.with_notes().await;
    for sat in [a, b] {
        sat.group
            .notes()
            .unwrap()
            .merge(note(&a.mac, 3, "the key is in the blue pot", 1))
            .await
            .unwrap();
    }
    let joined = a.joined().unwrap();
    let limit = limits().exchange;
    let same = a
        .group
        .get_notes(&To::heard(&b.found()), &joined, &b.mac, limit)
        .await
        .unwrap();
    assert_eq!(same, Shared::default());

    // B holds a note A lacks, so the digests differ and B's notes come back.
    b.group
        .notes()
        .unwrap()
        .merge(note(&b.mac, 4, "the bins go out on Monday", 1))
        .await
        .unwrap();
    let differ = a
        .group
        .get_notes(&To::heard(&b.found()), &joined, &b.mac, limit)
        .await
        .unwrap();
    // Its answer is all of B's notes: A's note comes back too, and A keeps it once.
    assert_eq!(
        differ.notes.keys().collect::<Vec<_>>(),
        vec![&key(&a.mac, 3), &key(&b.mac, 4)]
    );
}

/// `sat`'s notes for everyone, kept in a People over `dir` with the group's
/// store and push wired as the satellite wires them (ADR 0043). Turns the
/// switch on.
async fn with_people(sat: &Sat, dir: &tempfile::TempDir) -> Arc<crate::people::People> {
    let people = crate::people::People::open(
        &crate::people::Paths::beside(&dir.path().join("settings.toml")),
        "/nonexistent/speaker.onnx".into(),
    );
    sat.group
        .set_notes(Arc::new(crate::people::notes::GroupNotes::new(
            people.clone(),
            &sat.mac,
        )));
    let group = sat.group.clone();
    people.on_shared_change(&sat.mac, move |changes| group.notes_changed(changes));
    sat.group.set_share_notes(true).await.unwrap();
    people
}

#[tokio::test]
async fn a_note_for_everyone_saved_on_one_member_is_kept_by_the_others_under_their_own_ids() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let people_a = with_people(a, &dir_a).await;
    let people_b = with_people(b, &dir_b).await;
    // A learns from B's answer that it shares notes.
    all_find(&[a, b]);
    a.exchange(None).await;
    assert!(a.group.peer(&b.mac).unwrap().share_notes);

    people_a
        .set_note(crate::people::notes::NoteEdit {
            id: None,
            revision: None,
            list: crate::people::notes::EVERYONE.into(),
            text: "the key is in the blue pot".into(),
            source: crate::people::notes::Source::Voice,
        })
        .unwrap();
    arrives(|| people_b.notes().len() == 1).await;
    let got = people_b.notes().remove(0);
    let number = people_a.notes()[0].number;
    assert_eq!(
        (
            got.id.as_str(),
            got.origin.as_str(),
            got.number,
            got.text.as_str()
        ),
        ("n1", a.mac.as_str(), number, "the key is in the blue pot")
    );

    // B removes the note, and the removal reaches A.
    people_b.delete_note(&got.id).unwrap();
    arrives(|| people_a.notes().is_empty()).await;
    assert!(
        people_a
            .shared_notes(&a.mac)
            .removed
            .contains(&key(&a.mac, number))
    );
}

#[tokio::test]
async fn save_note_says_that_the_note_for_everyone_is_shared_with_the_group() {
    let s = Sat::switched_on(&["Hall", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let dir = tempfile::tempdir().unwrap();
    let people = with_people(a, &dir).await;
    let heard = Arc::new(crate::tools::notes::RunNotes::default());
    let tools = DeviceTools::new(
        &ToolKit::new(crate::metrics::Counters::default())
            .with_group(a.group.clone())
            .with_people(people.clone()),
        mpsc::channel(64).0,
        a.status.subscribe(),
        Arc::new(AssistLive::empty()),
        Surface::Run,
        Caller::Run(RunId(1)),
    )
    .with_notes(heard.clone());
    heard.hear(None, "The key is in the blue pot");
    let saved = tools
        .call("save_note", json!({"text": "The key is in the blue pot"}))
        .await;
    assert_eq!(
        saved.text,
        "Saved to the notes for everyone, shared with the satellite group (n1): The key is in the blue pot."
    );
    heard.hear(None, "The key is in the green pot");
    let replaced = tools
        .call(
            "save_note",
            json!({"text": "The key is in the green pot", "replaces": "n1"}),
        )
        .await;
    assert_eq!(
        replaced.text,
        "Replaced n1 in the notes for everyone, shared with the satellite group: The key is in the green pot."
    );
}

/// The baby monitor (ADR 0046): a member plays a room over a stream on the
/// group's TLS port.
const NONCE: [u8; 16] = [7; 16];

/// What a listener's stream yields: each message as it opened, or the
/// refusal or error that ended the call.
type Messages = mpsc::UnboundedReceiver<Result<PeerMonitorMessage, ConnectError>>;

/// `from`'s request to play `sat`'s room in `mode`, signed with `group`'s key.
fn monitor_request(group: &Joined, from: &Sat, mode: BabyMonitorMode) -> PeerEnvelope {
    let request = PeerMonitorRequest {
        sender: hello(from).sender,
        mode: mode.into(),
        nonce: NONCE.to_vec(),
        ..Default::default()
    };
    Sat::sealed(group, from, Rpc::Monitor, &request)
}

/// `from` plays `sat`'s room. The stream's messages, opened with `group`'s
/// key, come on the returned channel, which closes when the stream ends.
fn listen(sat: &Sat, from: &Sat, group: &Joined, request: PeerEnvelope) -> Messages {
    let (tx, rx) = mpsc::unbounded_channel();
    let client = sat.peer_as(from);
    let (group, sat_mac) = (group.clone(), sat.mac.clone());
    tokio::spawn(async move {
        let mut stream = match client.monitor(request).await {
            Ok(stream) => stream,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        loop {
            match stream.message::<PeerEnvelope>().await {
                Ok(Some(message)) => {
                    let envelope = message.to_owned_message();
                    let opened = if same_mac(&envelope.sender_mac, &sat_mac) {
                        envelope::open::<PeerMonitorMessage>(
                            &group,
                            Rpc::Monitor.answer(),
                            (&envelope).into(),
                        )
                        .map_err(|e| ConnectError::internal(format!("{e:?}")))
                    } else {
                        Err(ConnectError::internal("signed by another satellite"))
                    };
                    if tx.send(opened).is_err() {
                        return;
                    }
                }
                Ok(None) => return,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            }
        }
    });
    rx
}

/// The stream's next item, within five seconds. `None` once it has closed.
async fn next_item(rx: &mut Messages) -> Option<Result<PeerMonitorMessage, ConnectError>> {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("an item within 5 s")
}

/// The stream's next message, which must open.
async fn next_message(rx: &mut Messages) -> PeerMonitorMessage {
    next_item(rx)
        .await
        .expect("the stream is open")
        .expect("a message that opens")
}

/// The next message, which must follow `seq` by one, with the request's
/// nonce.
async fn next_in_order(rx: &mut Messages, seq: &mut u64) -> PeerMonitorMessage {
    let message = next_message(rx).await;
    assert_eq!(message.seq, *seq + 1, "the sequence numbers rise by one");
    assert_eq!(message.nonce, NONCE.to_vec());
    *seq = message.seq;
    message
}

/// The stream's `started`, which must come first with sequence number 0.
/// Returns that number.
async fn started(rx: &mut Messages) -> u64 {
    let message = next_message(rx).await;
    assert_eq!(message.seq, 0);
    assert_eq!(message.nonce, NONCE.to_vec());
    let Some(Event::Started(body)) = &message.event else {
        panic!("started first");
    };
    assert_eq!(body.sample_rate, 16_000);
    0
}

/// Reads the stream until it ends with `ended`, and returns the reason. The
/// stream closes after it.
async fn until_ended(rx: &mut Messages, seq: &mut u64) -> PeerMonitorEndReason {
    let reason = loop {
        let message = next_in_order(rx, seq).await;
        if let Some(Event::Ended(end)) = &message.event {
            break end.reason.as_known().expect("a known reason");
        }
    };
    assert!(
        next_item(rx).await.is_none(),
        "the stream closes after ended"
    );
    reason
}

/// 100 ms of `value`, as `capture_loop` feeds it.
fn feed(monitor: &BabyMonitor, value: i16) {
    for _ in 0..5 {
        monitor.frame(&[value; 320]);
    }
}

/// The first sample of an audio message.
fn first_sample(message: &PeerMonitorMessage) -> i16 {
    let Some(Event::Audio(bytes)) = &message.event else {
        panic!("audio");
    };
    i16::from_le_bytes([bytes[0], bytes[1]])
}

#[tokio::test]
async fn a_room_that_is_off_refuses_a_listener_with_the_reason() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let Some(Err(e)) = next_item(&mut rx).await else {
        panic!("refused");
    };
    assert_eq!(e.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        e.message.as_deref(),
        Some("The baby monitor on Nursery is off. Hold Action on it for 2 seconds.")
    );
    assert!(a.monitor.snapshot().played_by.is_empty());
}

#[tokio::test]
async fn a_member_hears_a_room_that_is_on_in_always_mode_in_order() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let mut seq = started(&mut rx).await;
    for k in 1..=3i16 {
        feed(&a.monitor, k * 100);
    }
    // Heartbeats may come between the chunks; the audio is in order.
    for k in 1..=3i16 {
        let message = loop {
            let message = next_in_order(&mut rx, &mut seq).await;
            if matches!(message.event, Some(Event::Audio(_))) {
                break message;
            }
        };
        assert_eq!(first_sample(&message), k * 100);
    }
    let names: Vec<String> = a
        .monitor
        .snapshot()
        .played_by
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(names, ["Kitchen"]);
}

#[tokio::test]
async fn a_member_gets_a_heartbeat_that_says_the_room_is_not_muted() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let mut seq = started(&mut rx).await;
    let heartbeat = loop {
        let message = next_in_order(&mut rx, &mut seq).await;
        if let Some(Event::Heartbeat(beat)) = &message.event {
            break beat.clone();
        }
    };
    assert!(!heartbeat.muted);
}

#[tokio::test]
async fn three_members_play_a_room_and_a_fourth_is_refused() {
    let s = Sat::switched_on(&["Nursery", "Kitchen", "Hall", "Office", "Attic"]).await;
    let a = &s[0];
    grouped(&s.iter().collect::<Vec<&Sat>>()).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    // The first three stay connected.
    let mut playing = Vec::new();
    for listener in &s[1..4] {
        let mut rx = listen(
            a,
            listener,
            &group,
            monitor_request(&group, listener, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
        );
        started(&mut rx).await;
        playing.push(rx);
    }
    let mut names: Vec<String> = a
        .monitor
        .snapshot()
        .played_by
        .into_iter()
        .map(|l| l.name)
        .collect();
    names.sort();
    assert_eq!(names, ["Hall", "Kitchen", "Office"]);
    let mut fourth = listen(
        a,
        &s[4],
        &group,
        monitor_request(&group, &s[4], BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let Some(Err(e)) = next_item(&mut fourth).await else {
        panic!("refused");
    };
    assert_eq!(
        e.message.as_deref(),
        Some("3 satellites play Nursery already.")
    );
}

#[tokio::test]
async fn a_room_with_a_password_refuses_a_listener_without_one() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    a.auth.set_password_for_test("correct horse").await;
    let mode = BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS;
    let mut rx = listen(a, b, &group, monitor_request(&group, b, mode));
    let Some(Err(e)) = next_item(&mut rx).await else {
        panic!("refused");
    };
    assert_eq!(e.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        e.message.as_deref(),
        Some(
            "Nursery has a dashboard password and this satellite doesn't. \
             Set one on this satellite first."
        )
    );
    // Once the listener has one too, it plays.
    b.auth.set_password_for_test("another horse").await;
    let mut rx = listen(a, b, &group, monitor_request(&group, b, mode));
    started(&mut rx).await;
}

#[tokio::test]
async fn a_member_turns_a_room_off_and_its_listeners_hear_it() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let mut seq = started(&mut rx).await;
    let body = PeerHello {
        sender: hello(b).sender,
        ..Default::default()
    };
    let answer = a
        .peer_as(b)
        .monitor_off(Sat::sealed(&group, b, Rpc::MonitorOff, &body))
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    assert!(same_mac(&answer.sender_mac, &a.mac));
    envelope::open::<PeerHello>(&group, Rpc::MonitorOff.answer(), (&answer).into()).unwrap();
    assert!(!a.monitor.is_on());
    assert_eq!(
        until_ended(&mut rx, &mut seq).await,
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_TURNED_OFF
    );
}

#[tokio::test]
async fn turning_off_a_room_that_is_off_succeeds() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    let body = PeerHello {
        sender: hello(b).sender,
        ..Default::default()
    };
    let answer = a
        .peer_as(b)
        .monitor_off(Sat::sealed(&group, b, Rpc::MonitorOff, &body))
        .await;
    assert!(answer.is_ok(), "{answer:?}");
}

#[tokio::test]
async fn a_listener_that_is_removed_hears_it_and_the_stream_ends() {
    // Removing one of two leaves the group with one member, which ends it:
    // a third keeps it a group (ADR 0026).
    let s = Sat::switched_on(&["Nursery", "Kitchen", "Hall"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[&s[0], &s[1], &s[2]]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let mut seq = started(&mut rx).await;
    a.remove(b).await.unwrap();
    assert_eq!(
        until_ended(&mut rx, &mut seq).await,
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_REMOVED
    );
}

#[tokio::test]
async fn a_member_dashboard_turns_a_room_off_for_its_listeners() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    let mut rx = listen(
        a,
        b,
        &group,
        monitor_request(&group, b, BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS),
    );
    let mut seq = started(&mut rx).await;
    b.assistant
        .turn_off_baby_monitor(TurnOffBabyMonitorRequest {
            mac: a.mac.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!a.monitor.is_on());
    assert_eq!(
        until_ended(&mut rx, &mut seq).await,
        PeerMonitorEndReason::PEER_MONITOR_END_REASON_TURNED_OFF
    );
}

#[tokio::test]
async fn a_members_view_shows_its_room_and_the_change_reaches_it_at_once() {
    let s = Sat::switched_on(&["Nursery", "Kitchen"]).await;
    let (a, b) = (&s[0], &s[1]);
    grouped(&[a, b]).await;
    a.monitor.turn_on();
    arrives(|| b.group.peer(&a.mac).is_some_and(|peer| peer.baby_monitor)).await;
    let view = b.view().await;
    let member = view.members.iter().find(|m| m.mac == a.mac).unwrap();
    assert_eq!(member.baby_monitor, Some(true));

    a.assistant
        .turn_off_baby_monitor(TurnOffBabyMonitorRequest::default())
        .await
        .unwrap();
    arrives(|| b.group.peer(&a.mac).is_some_and(|peer| !peer.baby_monitor)).await;
    let view = b.view().await;
    let member = view.members.iter().find(|m| m.mac == a.mac).unwrap();
    assert_eq!(member.baby_monitor, Some(false));
}

#[tokio::test]
async fn a_member_that_stops_reading_loses_its_place_after_the_stall_limit() {
    let stall = Limits {
        stall: Duration::from_millis(300),
        ..limits()
    };
    let a = Sat::start_with(1, "Nursery", stall).await;
    a.service.set_group_switch(true).await.unwrap();
    a.listen().await;
    let b = Sat::start(2, "Kitchen").await;
    b.service.set_group_switch(true).await.unwrap();
    b.listen().await;
    grouped(&[&a, &b]).await;
    let group = a.joined().unwrap();
    a.monitor.turn_on();
    // The stream is open, and nothing reads it.
    let _stream = a
        .peer_as(&b)
        .monitor(monitor_request(
            &group,
            &b,
            BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS,
        ))
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert_eq!(a.monitor.snapshot().played_by.len(), 1);
    // Each chunk is read by the stream only while the test yields: the
    // stream's messages fill the kernel's buffers, and then the stream stalls.
    for _ in 0..20_000 {
        feed(&a.monitor, 1000);
        tokio::task::yield_now().await;
    }
    arrives(|| a.monitor.snapshot().played_by.is_empty()).await;
    assert!(
        a.monitor
            .tap
            .subscribe(crate::monitor::tap::Mode::Always)
            .is_ok()
    );
}

/// A call has the live lane, so no room plays during one (ADR 0037).
#[tokio::test]
async fn a_room_is_refused_during_a_call() {
    use crate::monitor::tap::Mode as Listen;
    let sats = Sat::switched_on(&["Kitchen", "Hall"]).await;
    let (kitchen, hall) = (&sats[0], &sats[1]);
    grouped(&[kitchen, hall]).await;
    kitchen.calls.set_busy(true);
    let refused = kitchen
        .listener
        .start(&hall.mac, Listen::OnNoise)
        .await
        .unwrap_err();
    assert!(
        refused.sentence().contains("In a call"),
        "{}",
        refused.sentence()
    );
    assert!(kitchen.listener.playing().is_none());
}

/// A room plays only from a group the satellite is in, and only a member of
/// it (ADR 0046). A refusal reaches the caller, and nothing is saved.
#[tokio::test]
async fn a_room_is_refused_and_saved_nothing_when_it_cannot_play() {
    use crate::monitor::tap::Mode as Listen;
    let sats = Sat::switched_on(&["Kitchen", "Hall"]).await;
    let (kitchen, hall) = (&sats[0], &sats[1]);
    let no_group = kitchen
        .listener
        .start(&hall.mac, Listen::OnNoise)
        .await
        .unwrap_err();
    assert!(
        no_group.sentence().contains("no group"),
        "{}",
        no_group.sentence()
    );
    grouped(&[kitchen, hall]).await;
    let own = kitchen
        .listener
        .start(&kitchen.mac, Listen::OnNoise)
        .await
        .unwrap_err();
    assert!(own.sentence().contains("own room"), "{}", own.sentence());
    let stranger = kitchen
        .listener
        .start("02:00:00:00:00:09", Listen::Always)
        .await
        .unwrap_err();
    assert!(
        stranger.sentence().contains("isn't in"),
        "{}",
        stranger.sentence()
    );
    // At volume 0 the room is refused before the search.
    kitchen.status.send_modify(|s| s.volume = 0);
    let silent = kitchen
        .listener
        .start(&hall.mac, Listen::OnNoise)
        .await
        .unwrap_err();
    assert!(
        silent.sentence().contains("volume"),
        "{}",
        silent.sentence()
    );
    kitchen.status.send_modify(|s| s.volume = 50);
    // A room that is off refuses the stream, which is an error to the caller.
    assert!(
        kitchen
            .listener
            .start(&hall.mac, Listen::OnNoise)
            .await
            .is_err()
    );
    assert!(kitchen.service.group().room.is_none());
    assert!(kitchen.listener.playing().is_none());
    // Nothing plays, so stopping is quiet.
    kitchen.listener.stop().await;
}

/// The listener's room, once it plays: the satellites grouped, and `nursery`
/// on (ADR 0046).
async fn playing_nursery(sats: &[Sat]) -> (&Sat, &Sat) {
    let (kitchen, nursery) = (&sats[0], &sats[1]);
    grouped(&[kitchen, nursery]).await;
    nursery.monitor.turn_on();
    kitchen
        .listener
        .start(&nursery.mac, crate::monitor::tap::Mode::Always)
        .await
        .unwrap();
    (kitchen, nursery)
}

/// A listener plays a room that is on: the room's audio reaches its lane,
/// and it says the room is playing (ADR 0046).
#[tokio::test]
async fn a_listener_plays_a_room_that_is_on_and_its_audio_reaches_the_lane() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    let (kitchen, nursery) = playing_nursery(&s).await;
    assert_eq!(
        kitchen.listener.playing().map(|(mac, _)| mac),
        Some(nursery.mac.clone())
    );
    feed(&nursery.monitor, 1000);
    arrives(|| *kitchen.lane.samples.lock().unwrap() > 0).await;
    assert_eq!(kitchen.lane.calls.lock().unwrap().first(), Some(&"open"));
    arrives(|| kitchen.monitor_said(|n| matches!(n, Note::Say(Phrase::Playing { .. })))).await;
}

/// The room's turn-off ends the listener's run quietly: nothing plays, the
/// room is forgotten, and the listener says it was turned off, with no alarm
/// (ADR 0046).
#[tokio::test]
async fn a_room_turned_off_ends_quietly_and_is_forgotten() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    let (kitchen, nursery) = playing_nursery(&s).await;
    feed(&nursery.monitor, 1000);
    arrives(|| *kitchen.lane.samples.lock().unwrap() > 0).await;
    nursery.monitor.turn_off();
    // The room is forgotten last: it is cleared after nothing plays.
    arrives(|| kitchen.service.group().room.is_none()).await;
    assert!(kitchen.listener.playing().is_none());
    arrives(|| kitchen.monitor_said(|n| matches!(n, Note::Say(Phrase::TurnedOff { .. })))).await;
    assert!(!kitchen.monitor_said(|n| matches!(n, Note::Alarm)));
}

/// The room's group switched off is a broken link, not a quiet end: the run
/// keeps its room, and the state shows the link as connecting (ADR 0046).
#[tokio::test]
async fn a_room_whose_group_goes_off_is_a_broken_link_that_reconnects() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    let (kitchen, nursery) = playing_nursery(&s).await;
    nursery.service.set_group_switch(false).await.unwrap();
    arrives(|| {
        kitchen
            .monitor
            .snapshot()
            .playing
            .is_some_and(|p| p.link == Link::Connecting)
    })
    .await;
    assert_eq!(
        kitchen.listener.playing().map(|(mac, _)| mac),
        Some(nursery.mac.clone())
    );
    assert!(kitchen.service.group().room.is_some());
}

/// `sat`'s brain calls `baby_monitor` (ADR 0046).
async fn play(sat: &Sat, args: Value) -> ToolOutput {
    tools_on(sat, Surface::Run).call("baby_monitor", args).await
}

/// Whether `sat`'s brain on `surface` is offered `baby_monitor`.
async fn offers_baby_monitor(sat: &Sat, surface: Surface) -> bool {
    tools_on(sat, surface)
        .specs()
        .await
        .iter()
        .any(|s| s.name == "baby_monitor")
}

/// The brain is offered `baby_monitor` in a group with another member, and
/// not over /mcp (ADR 0046).
#[tokio::test]
async fn baby_monitor_is_offered_in_a_group_and_not_over_mcp() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    let (kitchen, nursery) = (&s[0], &s[1]);
    assert!(!offers_baby_monitor(kitchen, Surface::Run).await);
    grouped(&[kitchen, nursery]).await;
    // A member's mode arrives with its signed exchange.
    kitchen.exchange(None).await;
    assert!(offers_baby_monitor(kitchen, Surface::Run).await);
    assert!(!offers_baby_monitor(kitchen, Surface::Mcp).await);
}

/// `listen` plays the room it names, and the result says the listener says
/// so itself. A name no one has is an error (ADR 0046).
#[tokio::test]
async fn listen_plays_the_room_it_names() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    let (kitchen, nursery) = (&s[0], &s[1]);
    grouped(&[kitchen, nursery]).await;
    nursery.monitor.turn_on();
    kitchen.exchange(None).await;
    let out = play(
        kitchen,
        json!({"action": "listen", "satellite": "nursery", "mode": "always"}),
    )
    .await;
    assert_eq!(
        out,
        ToolOutput::ok(
            "Playing Nursery's baby monitor. The satellite says so itself, so don't repeat it."
        )
    );
    assert_eq!(
        kitchen.listener.playing().map(|(mac, _)| mac),
        Some(nursery.mac.clone())
    );
    let unknown = play(kitchen, json!({"action": "listen", "satellite": "Attic"})).await;
    assert!(unknown.is_error, "{}", unknown.text);
}

/// Without a name, `listen` plays the one other member's room that is on.
#[tokio::test]
async fn listen_without_a_name_plays_the_one_room_that_is_on() {
    let s = Sat::switched_on(&["Kitchen", "Nursery", "Hall"]).await;
    grouped(&[&s[0], &s[1], &s[2]]).await;
    let (kitchen, nursery) = (&s[0], &s[1]);
    nursery.monitor.turn_on();
    kitchen.exchange(None).await;
    let out = play(kitchen, json!({"action": "listen"})).await;
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        kitchen.listener.playing().map(|(mac, _)| mac),
        Some(nursery.mac.clone())
    );
}

/// Without a name, `listen` refuses with no room on, and names the two that
/// are on (ADR 0046).
#[tokio::test]
async fn listen_without_a_name_refuses_with_none_or_two_on() {
    let s = Sat::switched_on(&["Kitchen", "Nursery", "Hall"]).await;
    grouped(&[&s[0], &s[1], &s[2]]).await;
    let kitchen = &s[0];
    kitchen.exchange(None).await;
    let none = play(kitchen, json!({"action": "listen"})).await;
    assert_eq!(
        none,
        ToolOutput::error(
            "No member's baby monitor is on. Hold Action for 2 seconds on the satellite in the room to turn it on."
        )
    );
    s[1].monitor.turn_on();
    s[2].monitor.turn_on();
    kitchen.exchange(None).await;
    let two = play(kitchen, json!({"action": "listen"})).await;
    assert!(two.is_error, "{}", two.text);
    assert!(
        two.text.contains("Hall") && two.text.contains("Nursery"),
        "{}",
        two.text
    );
    assert!(kitchen.listener.playing().is_none());
}

/// `stop` works when nothing plays, and stops the room that does (ADR 0046).
#[tokio::test]
async fn stop_works_when_nothing_plays() {
    let s = Sat::switched_on(&["Kitchen", "Nursery"]).await;
    grouped(&[&s[0], &s[1]]).await;
    let (kitchen, nursery) = (&s[0], &s[1]);
    kitchen.exchange(None).await;
    assert_eq!(
        play(kitchen, json!({"action": "stop"})).await,
        ToolOutput::ok("No baby monitor was playing.")
    );
    nursery.monitor.turn_on();
    kitchen.exchange(None).await;
    play(kitchen, json!({"action": "listen", "satellite": "Nursery"})).await;
    assert_eq!(
        play(kitchen, json!({"action": "stop"})).await,
        ToolOutput::ok("Stopped playing Nursery's baby monitor.")
    );
    assert!(kitchen.listener.playing().is_none());
}

/// The call id the call tests use.
const CALL: CallId = [9; 16];

/// `from`'s call `rpc` to `to` with `body`, signed with `group`'s key: the
/// answer, opened, or the refusal.
async fn call_peer<Req: buffa::Message, Resp: buffa::Message>(
    to: &Sat,
    from: &Sat,
    group: &Joined,
    rpc: Rpc,
    body: &Req,
) -> Result<Resp, ConnectError> {
    let client = to.peer_as(from);
    let call = Sat::sealed(group, from, rpc, body);
    let answer = match rpc {
        Rpc::Ring => client.ring(call).await,
        Rpc::PickUp => client.pick_up(call).await,
        Rpc::HangUp => client.hang_up(call).await,
        _ => panic!("the call tests make only the call between members"),
    }?
    .into_view()
    .to_owned_message();
    assert!(same_mac(&answer.sender_mac, &to.mac));
    Ok(envelope::open(group, rpc.answer(), (&answer).into()).unwrap())
}

/// A ring from `from` for call `CALL`, with `sample_rate`.
fn ring_body(from: &Sat, sample_rate: u32) -> PeerRing {
    PeerRing {
        sender: hello(from).sender,
        call_id: CALL.to_vec(),
        everyone: false,
        sample_rate,
        ..Default::default()
    }
}

/// `sat` serves its microphone for call `CALL` to `to`, open or not.
fn serve_mic(sat: &Sat, to: &Sat, mic_open: bool) {
    sat.calls.serve(Some(Serving {
        id: CALL,
        mac: to.mac.clone(),
        mic_open,
    }));
}

/// `from`'s request for `sat`'s microphone in call `id`, with `nonce`.
fn audio_request(group: &Joined, from: &Sat, id: CallId, nonce: &[u8]) -> PeerEnvelope {
    let request = PeerCallAudioRequest {
        sender: hello(from).sender,
        call_id: id.to_vec(),
        nonce: nonce.to_vec(),
        ..Default::default()
    };
    Sat::sealed(group, from, Rpc::CallAudio, &request)
}

type CallMessages = mpsc::UnboundedReceiver<Result<PeerCallAudioMessage, ConnectError>>;

/// The stream of `sat`'s microphone that `from` pulls: each message opened
/// with `group`'s key, in order on the channel, which closes at the end.
fn hear(sat: &Sat, from: &Sat, group: &Joined, request: PeerEnvelope) -> CallMessages {
    let (tx, rx) = mpsc::unbounded_channel();
    let client = sat.peer_as(from);
    let (group, sat_mac) = (group.clone(), sat.mac.clone());
    tokio::spawn(async move {
        let mut stream = match client.call_audio(request).await {
            Ok(stream) => stream,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        loop {
            match stream.message::<PeerEnvelope>().await {
                Ok(Some(message)) => {
                    let envelope = message.to_owned_message();
                    let opened = if same_mac(&envelope.sender_mac, &sat_mac) {
                        envelope::open::<PeerCallAudioMessage>(
                            &group,
                            Rpc::CallAudio.answer(),
                            (&envelope).into(),
                        )
                        .map_err(|e| ConnectError::internal(format!("{e:?}")))
                    } else {
                        Err(ConnectError::internal("signed by another satellite"))
                    };
                    if tx.send(opened).is_err() {
                        return;
                    }
                }
                Ok(None) => return,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            }
        }
    });
    rx
}

/// The stream's next message, within five seconds, which must open.
async fn next_call(rx: &mut CallMessages) -> Option<PeerCallAudioMessage> {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("a message within 5 s")
        .map(|message| message.expect("a message that opens"))
}

/// The samples of an audio message.
fn samples(message: &PeerCallAudioMessage) -> Vec<i16> {
    let Some(CallAudioEvent::Audio(bytes)) = &message.event else {
        panic!("audio");
    };
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// Ring, answer and hang up go to the Brain in the owner's order: a ring the
/// satellite can't take is refused with its reason and the Brain is never
/// asked; a ring it can take is the Brain's answer, forwarded (ADR 0037).
#[tokio::test]
async fn a_ring_is_refused_in_the_owners_order_and_the_brain_answers_the_rest() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let group = kitchen.joined().unwrap();
    let refusal = |answer: &PeerRingResult| {
        assert!(!answer.ringing);
        answer.refusal.as_known()
    };

    // Home Assistant mode comes before Calls off.
    hallway.status.send_modify(|s| {
        s.mode = Mode::HomeAssistant;
        s.settings.calls = Some(false);
    });
    let answer: PeerRingResult = call_peer(
        hallway,
        kitchen,
        &group,
        Rpc::Ring,
        &ring_body(kitchen, 16_000),
    )
    .await
    .unwrap();
    assert_eq!(
        refusal(&answer),
        Some(PeerCallRefusal::PEER_CALL_REFUSAL_MODE)
    );

    hallway.status.send_modify(|s| s.mode = Mode::Standalone);
    let answer: PeerRingResult = call_peer(
        hallway,
        kitchen,
        &group,
        Rpc::Ring,
        &ring_body(kitchen, 16_000),
    )
    .await
    .unwrap();
    assert_eq!(
        refusal(&answer),
        Some(PeerCallRefusal::PEER_CALL_REFUSAL_CALLS_OFF)
    );

    // Another sample rate, then the Brain's answer, which is forwarded.
    hallway.status.send_modify(|s| s.settings.calls = None);
    let answer: PeerRingResult = call_peer(
        hallway,
        kitchen,
        &group,
        Rpc::Ring,
        &ring_body(kitchen, 8_000),
    )
    .await
    .unwrap();
    assert_eq!(
        refusal(&answer),
        Some(PeerCallRefusal::PEER_CALL_REFUSAL_UNAVAILABLE)
    );
    assert!(hallway.brain.call_seen().is_empty());

    hallway.brain.rings(Err(CallRefusal::Busy));
    let answer: PeerRingResult = call_peer(
        hallway,
        kitchen,
        &group,
        Rpc::Ring,
        &ring_body(kitchen, 16_000),
    )
    .await
    .unwrap();
    assert_eq!(
        refusal(&answer),
        Some(PeerCallRefusal::PEER_CALL_REFUSAL_BUSY)
    );

    hallway.brain.rings(Ok(()));
    let answer: PeerRingResult = call_peer(
        hallway,
        kitchen,
        &group,
        Rpc::Ring,
        &ring_body(kitchen, 16_000),
    )
    .await
    .unwrap();
    assert!(answer.ringing);
    assert_eq!(
        answer.refusal.as_known(),
        Some(PeerCallRefusal::PEER_CALL_REFUSAL_UNSPECIFIED)
    );
    assert_eq!(
        hallway.brain.call_seen(),
        [
            format!("ring {}", kitchen.mac),
            format!("ring {}", kitchen.mac)
        ]
    );
}

/// A ring whose call id isn't 16 bytes is an invalid argument, as the
/// other calls' ids are (ADR 0037).
#[tokio::test]
async fn a_call_id_that_isnt_16_bytes_is_refused_as_invalid() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let group = kitchen.joined().unwrap();
    let mut ring = ring_body(kitchen, 16_000);
    ring.call_id = vec![1; 3];
    let refused = call_peer::<_, PeerRingResult>(hallway, kitchen, &group, Rpc::Ring, &ring)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidArgument);
    assert!(hallway.brain.call_seen().is_empty());
}

/// A pick-up says whether the call connects, and a hang-up reaches the Brain
/// with its reason. An unset reason means hung up (ADR 0037).
#[tokio::test]
async fn pick_up_and_hang_up_reach_the_brain() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let group = kitchen.joined().unwrap();
    let pick = PeerPickUp {
        sender: hello(hallway).sender,
        call_id: CALL.to_vec(),
        ..Default::default()
    };
    let answer: PeerPickUpResult = call_peer(kitchen, hallway, &group, Rpc::PickUp, &pick)
        .await
        .unwrap();
    assert!(answer.connected);
    kitchen.brain.picks(false);
    let answer: PeerPickUpResult = call_peer(kitchen, hallway, &group, Rpc::PickUp, &pick)
        .await
        .unwrap();
    assert!(!answer.connected);

    let hang_up = PeerHangUp {
        sender: hello(hallway).sender,
        call_id: CALL.to_vec(),
        reason: PeerCallEndReason::PEER_CALL_END_REASON_DECLINED.into(),
        ..Default::default()
    };
    let _: PeerHello = call_peer(kitchen, hallway, &group, Rpc::HangUp, &hang_up)
        .await
        .unwrap();
    let unset = PeerHangUp {
        reason: PeerCallEndReason::PEER_CALL_END_REASON_UNSPECIFIED.into(),
        ..hang_up.clone()
    };
    let _: PeerHello = call_peer(kitchen, hallway, &group, Rpc::HangUp, &unset)
        .await
        .unwrap();
    assert_eq!(
        kitchen.brain.call_seen(),
        [
            format!("pick up {}", hallway.mac),
            format!("pick up {}", hallway.mac),
            format!("hang up {} Declined", hallway.mac),
            format!("hang up {} HungUp", hallway.mac),
        ]
    );
}

/// The Calls the Brain uses: a member that refuses is the Brain's refusal,
/// and one the search doesn't list is unavailable (ADR 0037).
#[tokio::test]
async fn the_brain_hears_a_refusal_and_an_unlisted_member_is_unavailable() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let to = CallMember {
        mac: hallway.mac.clone(),
        name: "Hallway".into(),
    };
    hallway.brain.rings(Err(CallRefusal::Muted));
    assert_eq!(
        kitchen.calls.ring(&to, CALL, false).await,
        Err(CallRefusal::Muted)
    );
    let stranger = CallMember {
        mac: "02:00:00:00:00:09".into(),
        name: "Stranger".into(),
    };
    assert_eq!(
        kitchen.calls.ring(&stranger, CALL, false).await,
        Err(CallRefusal::Unavailable)
    );
    assert!(!kitchen.calls.pick_up(&stranger, CALL).await);
}

/// The call's audio is silent until the Brain opens the microphone, and
/// nothing from the tap before that is sent: the tap is subscribed only
/// then (ADR 0037).
#[tokio::test]
async fn call_audio_is_silent_until_the_brain_opens_the_microphone() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let group = kitchen.joined().unwrap();
    serve_mic(kitchen, hallway, false);
    // Before the stream starts, and while the microphone is closed.
    kitchen.calls.tap.frame(&[1000; 320]);
    let mut rx = hear(
        kitchen,
        hallway,
        &group,
        audio_request(&group, hallway, CALL, NONCE.as_slice()),
    );
    let mut seq = 0;
    for _ in 0..3 {
        let message = next_call(&mut rx).await.unwrap();
        assert_eq!(message.seq, seq);
        assert_eq!(message.nonce, NONCE.to_vec());
        assert_eq!(samples(&message), vec![0; 320], "silence while closed");
        seq += 1;
    }

    serve_mic(kitchen, hallway, true);
    // Let the stream notice the change and subscribe: a frame fed before that
    // is dropped, as it should be, and would leave the read below waiting.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut heard = false;
    for _ in 0..50 {
        kitchen.calls.tap.frame(&[500; 320]);
        let message = next_call(&mut rx).await.unwrap();
        assert_eq!(message.seq, seq);
        seq += 1;
        let frame = samples(&message);
        assert!(!frame.contains(&1000), "nothing from before the open");
        if frame.first() == Some(&500) {
            heard = true;
            break;
        }
    }
    assert!(heard, "the microphone's frames arrive once it is open");
}

/// A stream for a call that isn't the one served, or a member that isn't in
/// the call, is refused (ADR 0037).
#[tokio::test]
async fn call_audio_is_refused_for_another_call_or_another_member() {
    let s = Sat::switched_on(&["Kitchen", "Hallway", "Nursery"]).await;
    let (kitchen, hallway, nursery) = (&s[0], &s[1], &s[2]);
    grouped(&[kitchen, hallway, nursery]).await;
    let group = kitchen.joined().unwrap();
    serve_mic(kitchen, hallway, false);

    let mut other_call = hear(
        kitchen,
        hallway,
        &group,
        audio_request(&group, hallway, [7; 16], NONCE.as_slice()),
    );
    let refused = other_call.recv().await.unwrap().unwrap_err();
    assert_eq!(refused.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        refused.message.as_deref(),
        Some("Kitchen isn't in a call with Hallway.")
    );

    let mut other_member = hear(
        kitchen,
        nursery,
        &group,
        audio_request(&group, nursery, CALL, NONCE.as_slice()),
    );
    let refused = other_member.recv().await.unwrap().unwrap_err();
    assert_eq!(refused.code, ErrorCode::FailedPrecondition);
    assert_eq!(
        refused.message.as_deref(),
        Some("Kitchen isn't in a call with Nursery.")
    );
}

/// A listener that falls behind is told how many chunks it missed, and the
/// audio after the gap is the newest (ADR 0037).
#[tokio::test]
async fn a_listener_that_falls_behind_is_told_of_the_gap() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let group = kitchen.joined().unwrap();
    serve_mic(kitchen, hallway, true);
    let mut rx = hear(
        kitchen,
        hallway,
        &group,
        audio_request(&group, hallway, CALL, NONCE.as_slice()),
    );
    // Let the stream subscribe to the tap, then feed it faster than it reads:
    // its queue keeps ten frames, so the first twenty of thirty are dropped.
    tokio::time::sleep(Duration::from_millis(100)).await;
    for k in 1..=30i16 {
        kitchen.calls.tap.frame(&[k; 320]);
    }
    let gap = next_call(&mut rx).await.unwrap();
    assert_eq!(gap.seq, 0);
    assert!(matches!(gap.event, Some(CallAudioEvent::Gap(20))));
    let newest = next_call(&mut rx).await.unwrap();
    assert_eq!(newest.seq, 1);
    assert_eq!(
        samples(&newest)[0],
        21,
        "the audio after the gap is the newest"
    );
}

/// A call is rung, answered, carries audio both ways and is hung up by the
/// caller; each side's Brain hears the steps (ADR 0037).
#[tokio::test]
async fn a_call_is_rung_answered_carries_audio_both_ways_and_is_hung_up_by_the_caller() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let (media_kitchen, media_hallway) = connected(kitchen, hallway).await;
    carry(kitchen, hallway).await;
    assert!(
        kitchen.call_lane.samples.lock().unwrap().contains(&700),
        "the kitchen hears the hallway's microphone"
    );
    assert!(
        hallway.call_lane.samples.lock().unwrap().contains(&300),
        "the hallway hears the kitchen's microphone"
    );
    arrives(|| kitchen.brain.call_seen().contains(&"AudioThere".to_owned())).await;

    let to_hallway = CallMember {
        mac: hallway.mac.clone(),
        name: "Hallway".into(),
    };
    kitchen
        .calls
        .hang_up(&to_hallway, CALL, EndReason::HungUp)
        .await;
    arrives(|| {
        hallway
            .brain
            .call_seen()
            .contains(&format!("hang up {} HungUp", kitchen.mac))
    })
    .await;
    serve_mic(kitchen, hallway, false);
    serve_mic(hallway, kitchen, false);
    drop(media_kitchen);
    drop(media_hallway);
    assert_eq!(
        kitchen.call_lane.calls.lock().unwrap().as_slice(),
        ["open", "close"]
    );
}

/// The same call, hung up by the member that answered.
#[tokio::test]
async fn a_call_is_hung_up_by_the_callee_too() {
    let s = Sat::switched_on(&["Kitchen", "Hallway"]).await;
    let (kitchen, hallway) = (&s[0], &s[1]);
    grouped(&[kitchen, hallway]).await;
    let (_media_kitchen, _media_hallway) = connected(kitchen, hallway).await;
    let to_kitchen = CallMember {
        mac: kitchen.mac.clone(),
        name: "Kitchen".into(),
    };
    hallway
        .calls
        .hang_up(&to_kitchen, CALL, EndReason::HungUp)
        .await;
    arrives(|| {
        kitchen
            .brain
            .call_seen()
            .contains(&format!("hang up {} HungUp", hallway.mac))
    })
    .await;
}

/// Rings `hallway` from `kitchen` through the Calls, has it answered, and
/// serves each side's microphone to the other. Returns each side's `Media`,
/// kitchen's first.
async fn connected(kitchen: &Sat, hallway: &Sat) -> (Media, Media) {
    let to_hallway = CallMember {
        mac: hallway.mac.clone(),
        name: "Hallway".into(),
    };
    let to_kitchen = CallMember {
        mac: kitchen.mac.clone(),
        name: "Kitchen".into(),
    };
    kitchen.calls.ring(&to_hallway, CALL, false).await.unwrap();
    assert_eq!(hallway.brain.call_seen(), [format!("ring {}", kitchen.mac)]);
    assert!(hallway.calls.pick_up(&to_kitchen, CALL).await);
    serve_mic(kitchen, hallway, true);
    serve_mic(hallway, kitchen, true);
    let media_kitchen = Media::with_lane(
        kitchen.calls.clone(),
        to_hallway,
        CALL,
        Some(kitchen.call_lane.clone() as Arc<dyn CallLane>),
        kitchen.brain.inputs.clone(),
    );
    let media_hallway = Media::with_lane(
        hallway.calls.clone(),
        to_kitchen,
        CALL,
        Some(hallway.call_lane.clone() as Arc<dyn CallLane>),
        hallway.brain.inputs.clone(),
    );
    (media_kitchen, media_hallway)
}

/// Feeds each side's microphone to its tap for a second: 300 from the
/// kitchen, 700 from the hallway.
async fn carry(kitchen: &Sat, hallway: &Sat) {
    for _ in 0..50 {
        kitchen.calls.tap.frame(&[300; 320]);
        hallway.calls.tap.frame(&[700; 320]);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
