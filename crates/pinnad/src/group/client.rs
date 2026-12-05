//! Calls to another member's `PeerService` (ADR 0026), on its own TLS port
//! (ADR 0041), by IP address.
//!
//! A member is called at the addresses the search heard (ADR 0021): the
//! first IPv4 address, then the first IPv6 address, each with its own
//! connect limit. The call-back that merges an unknown caller's list goes to
//! the address that call came from instead. Every answer but `Join`'s is
//! signed, and one whose tag doesn't verify counts as no answer: it never
//! makes a satellite forget the group.
//!
//! Each call opens its own connection: TCP, then TLS 1.3 with this
//! satellite's key, pinned to the member's key hash from the member list
//! (or, for `Join`, recording the key the member shows). A handshake that
//! doesn't show the pinned key is no answer, as an unreachable member is.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use buffa::Message;
use connectrpc::client::{
    BoxFuture, CallOptions, ClientBody, ClientConfig, ClientTransport, ServerStream,
};
use connectrpc::{ConnectError, ErrorCode};
use hyper::body::Incoming;
use hyper::header::HOST;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use pinna_api::peer_monitor_message::Event;
use pinna_api::{
    PeerCallAudioMessage, PeerCallAudioRequest, PeerEnvelope, PeerEnvelopeView, PeerJoinRequest,
    PeerJoinResponse, PeerMonitorMessage, PeerMonitorRequest, PeerServiceClient,
};
use pinna_http::{NetError, trace};
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout};
use tokio_rustls::TlsConnector;

use super::envelope::{self, Rpc};
use super::model::same_mac;
use super::persisted::Joined;
use super::tls::{Identity, KeyHash, Seen};
use crate::satellites::Found;

/// Where a member is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct To {
    /// Tried in order, each until the connect limit.
    addresses: Vec<SocketAddr>,
}

impl To {
    /// At the addresses the search heard: its first IPv4 address, then its
    /// first IPv6 address, on the port its record and its calls name. A
    /// satellite that names no port runs an older Pinna, which is never
    /// called (ADR 0041): there are no addresses.
    pub fn heard(found: &Found) -> Self {
        let Some(port) = found.peer_port else {
            return Self {
                addresses: Vec::new(),
            };
        };
        let v4 = found.ipv4.first().map(|ip| IpAddr::V4(*ip));
        let v6 = found.ipv6.first().map(|ip| IpAddr::V6(*ip));
        Self {
            addresses: v4
                .into_iter()
                .chain(v6)
                .map(|ip| SocketAddr::new(ip, port))
                .collect(),
        }
    }

    /// At one address: where a call came from, on the port it named.
    pub fn at(address: SocketAddr) -> Self {
        Self {
            addresses: vec![address],
        }
    }
}

/// `Monitor` and `CallAudio` are streams: they are never sent as a signed call.
const STREAM_NOT_SIGNED: &str = "A stream is not a signed call.";

/// How long a stream may go without a message before the listener gives it
/// up (ADR 0046). A heartbeat comes every second.
pub const IDLE: Duration = Duration::from_secs(5);

/// Why a call brought no usable answer.
#[derive(Debug)]
pub enum Failed {
    /// Nothing answered in time, or nothing could be reached: or the member
    /// showed a key other than the one pinned.
    Unreachable(ConnectError),
    /// An answer came, but its tag, group or sender is wrong. It counts as
    /// no answer.
    BadAnswer,
    /// The member refused, with an unsigned Connect error.
    Refused(ConnectError),
}

impl Failed {
    /// The refusal a member that is in no group, or in another one, sends.
    pub fn is_not_in_this_group(&self) -> bool {
        matches!(self, Self::Refused(e)
            if e.code == ErrorCode::FailedPrecondition
                && e.message.as_deref() == Some(super::peer::NOT_IN_THIS_GROUP))
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(e) => write!(f, "no answer: {e}"),
            Self::BadAnswer => f.write_str("its answer isn't signed with the group's key"),
            Self::Refused(e) => write!(f, "refused: {e}"),
        }
    }
}

/// The client every call to another member goes through. It holds only the
/// connect limit: each call makes its own connection (ADR 0041).
#[derive(Clone, Copy)]
pub struct Client {
    connect: Duration,
}

impl Client {
    /// A client that gives each address `connect` to accept a connection.
    pub fn new(connect: Duration) -> Self {
        Self { connect }
    }

    /// Add the satellite at `to` to a group. The only unsigned call. The
    /// key the member shows is recorded and returned with its answer, so
    /// the adding satellite can pin it (trust on first use).
    pub async fn join(
        &self,
        to: &To,
        identity: &Identity,
        request: PeerJoinRequest,
        deadline: Duration,
    ) -> Result<(PeerJoinResponse, KeyHash), Failed> {
        self.reach(to, identity, None, "Join", deadline, |client, options| {
            let request = request.clone();
            async move {
                let answer = client.join_with_options(request, options).await?;
                Ok(answer.into_view().to_owned_message())
            }
        })
        .await
    }

    /// Call `rpc` on the member `peer_mac` at `to` with `body`, signed with
    /// `group`'s key as this satellite (`own_mac`), and open its signed
    /// answer. The connection is pinned to `expect`; without it, only
    /// `GetGroup` is sent, and its answer pins the key it showed.
    #[expect(clippy::too_many_arguments, reason = "each is one part of the call")]
    pub async fn signed<Req: Message, Resp: Message>(
        &self,
        to: &To,
        identity: &Identity,
        expect: Option<KeyHash>,
        rpc: Rpc,
        group: &Joined,
        own_mac: &str,
        peer_mac: &str,
        body: &Req,
        deadline: Duration,
    ) -> Result<(Resp, KeyHash), Failed> {
        if expect.is_none() && rpc != Rpc::GetGroup {
            return Err(Failed::Unreachable(ConnectError::unavailable(
                "Its TLS key isn't known yet, so nothing but its list is asked for.",
            )));
        }
        if matches!(rpc, Rpc::Monitor | Rpc::CallAudio) {
            return Err(Failed::Unreachable(ConnectError::internal(
                STREAM_NOT_SIGNED,
            )));
        }
        let call = envelope::seal(group, own_mac, rpc.call(), body);
        let (answer, key) = self
            .reach(
                to,
                identity,
                expect,
                rpc.name(),
                deadline,
                |client, options| {
                    let call = call.clone();
                    async move {
                        let answer = match rpc {
                            Rpc::GetGroup => client.get_group_with_options(call, options).await,
                            Rpc::PutGroup => client.put_group_with_options(call, options).await,
                            Rpc::GetNotes => client.get_notes_with_options(call, options).await,
                            Rpc::PutNotes => client.put_notes_with_options(call, options).await,
                            Rpc::Deliver => client.deliver_with_options(call, options).await,
                            Rpc::Call => client.call_with_options(call, options).await,
                            Rpc::MonitorOff => client.monitor_off_with_options(call, options).await,
                            Rpc::Ring => client.ring_with_options(call, options).await,
                            Rpc::PickUp => client.pick_up_with_options(call, options).await,
                            Rpc::HangUp => client.hang_up_with_options(call, options).await,
                            Rpc::Monitor | Rpc::CallAudio => {
                                Err(ConnectError::internal(STREAM_NOT_SIGNED))
                            }
                        }?;
                        Ok(answer.into_view().to_owned_message())
                    }
                },
            )
            .await?;
        open_answer(group, rpc, peer_mac, &answer).map(|body| (body, key))
    }

    /// Open the stream that plays the room of the member `peer_mac` at `to`
    /// (ADR 0046), requested with `request`, and read its `started` message.
    /// `deadline` covers the connection and that message, not the stream
    /// after it: a stream lasts as long as the member plays the room. Pinned
    /// to `expect`, as a signed call is.
    #[expect(clippy::too_many_arguments, reason = "each is one part of the call")]
    pub async fn monitor(
        &self,
        to: &To,
        identity: &Identity,
        expect: Option<KeyHash>,
        group: &Joined,
        own_mac: &str,
        peer_mac: &str,
        request: &PeerMonitorRequest,
        deadline: Duration,
    ) -> Result<(Monitor, PeerMonitorMessage), Failed> {
        let Some(expect) = expect else {
            return Err(Failed::Unreachable(ConnectError::unavailable(
                "Its TLS key isn't known yet, so nothing but its list is asked for.",
            )));
        };
        let call = envelope::seal(group, own_mac, Rpc::Monitor.call(), request);
        let started = Instant::now();
        let mut last = None;
        for address in &to.addresses {
            let left = deadline.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            let (transport, _) = Transport::new(*address, self.connect, identity, Some(expect))
                .map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e:#}")))
                })?;
            let client = PeerServiceClient::new(
                transport,
                ClientConfig::new(format!("http://{address}").parse().map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e}")))
                })?),
            );
            let first = timeout(left, async {
                let messages = client.monitor(call.clone()).await.map_err(classify)?;
                let mut monitor = Monitor {
                    messages,
                    group: group.clone(),
                    peer_mac: peer_mac.to_owned(),
                    sequence: Sequence::new(&request.nonce),
                };
                match monitor.next().await {
                    Ok(Some(message)) => Ok((monitor, message)),
                    Ok(None) => Err(Failed::Unreachable(ConnectError::unavailable(
                        "The stream ended before it started.",
                    ))),
                    Err(broke) => Err(broke.into_failed()),
                }
            })
            .await;
            match first {
                Err(_) => {
                    return Err(Failed::Unreachable(ConnectError::deadline_exceeded(
                        format!("{address} didn't answer within {deadline:?}"),
                    )));
                }
                Ok(Err(Failed::Unreachable(e))) if !connected(&e) => last = Some(e),
                Ok(Err(failed)) => return Err(failed),
                Ok(Ok(opened)) => return Ok(opened),
            }
        }
        Err(Failed::Unreachable(last.unwrap_or_else(|| {
            ConnectError::unavailable("The search heard no address for the satellite.")
        })))
    }

    /// Open the stream that carries the microphone of the member `peer_mac` at
    /// `to` in call `request.call_id` (ADR 0037). Pinned to `expect`, as a
    /// signed call is. It returns once the stream is open; its messages come
    /// from the reader, whose first message is the member's first 20 ms.
    #[expect(clippy::too_many_arguments, reason = "each is one part of the call")]
    pub async fn call_audio(
        &self,
        to: &To,
        identity: &Identity,
        expect: Option<KeyHash>,
        group: &Joined,
        own_mac: &str,
        peer_mac: &str,
        request: &PeerCallAudioRequest,
        deadline: Duration,
    ) -> Result<CallAudio, Failed> {
        let Some(expect) = expect else {
            return Err(Failed::Unreachable(ConnectError::unavailable(
                "Its TLS key isn't known yet, so nothing but its list is asked for.",
            )));
        };
        let call = envelope::seal(group, own_mac, Rpc::CallAudio.call(), request);
        let started = Instant::now();
        let mut last = None;
        for address in &to.addresses {
            let left = deadline.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            let (transport, _) = Transport::new(*address, self.connect, identity, Some(expect))
                .map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e:#}")))
                })?;
            let client = PeerServiceClient::new(
                transport,
                ClientConfig::new(format!("http://{address}").parse().map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e}")))
                })?),
            );
            match timeout(left, client.call_audio(call.clone())).await {
                Err(_) => {
                    return Err(Failed::Unreachable(ConnectError::deadline_exceeded(
                        format!("{address} didn't answer within {deadline:?}"),
                    )));
                }
                Ok(Err(e)) if !connected(&e) => last = Some(e),
                Ok(Err(e)) => return Err(classify(e)),
                Ok(Ok(messages)) => {
                    return Ok(CallAudio {
                        messages,
                        group: group.clone(),
                        peer_mac: peer_mac.to_owned(),
                        sequence: Sequence::new(&request.nonce),
                    });
                }
            }
        }
        Err(Failed::Unreachable(last.unwrap_or_else(|| {
            ConnectError::unavailable("The search heard no address for the satellite.")
        })))
    }

    /// Run `call` against each of `to`'s addresses in turn, until one is
    /// reached, all within `deadline`. Only a failure to connect or to
    /// handshake moves on to the next address: an answer, even a refusal, is
    /// the member's. With no address to try, nothing answered. Returns the
    /// answer and the key the member showed. Each address tried is a request
    /// for the debugging timeline, named `name`; no body is recorded.
    async fn reach<T, F, Fut>(
        &self,
        to: &To,
        identity: &Identity,
        expect: Option<KeyHash>,
        name: &str,
        deadline: Duration,
        call: F,
    ) -> Result<(T, KeyHash), Failed>
    where
        F: Fn(PeerServiceClient<Transport>, CallOptions) -> Fut,
        Fut: Future<Output = Result<T, ConnectError>>,
    {
        let started = Instant::now();
        let mut last = None;
        for address in &to.addresses {
            let left = deadline.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            let (transport, seen) = Transport::new(*address, self.connect, identity, expect)
                .map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e:#}")))
                })?;
            let client = PeerServiceClient::new(
                transport,
                ClientConfig::new(format!("http://{address}").parse().map_err(|e| {
                    Failed::Unreachable(ConnectError::internal(format!("calling {address}: {e}")))
                })?),
            );
            let options = CallOptions::default().with_timeout(left);
            let trace = trace::start(trace::Kind::Peer, name, &format!("https://{address}"));
            match timeout(left, call(client, options)).await {
                Err(_) => {
                    if let Some(trace) = trace {
                        trace.end(trace::Outcome::Failed(NetError::Timeout));
                    }
                    return Err(Failed::Unreachable(ConnectError::deadline_exceeded(
                        format!("{address} didn't answer within {deadline:?}"),
                    )));
                }
                Ok(Err(e)) if !connected(&e) => {
                    if let Some(trace) = trace {
                        trace.end(trace::Outcome::Failed(NetError::Unreachable));
                    }
                    last = Some(e);
                }
                Ok(done) => {
                    if let Some(trace) = trace {
                        // A refusal is the member's answer, with its status.
                        let status = done
                            .as_ref()
                            .err()
                            .map_or(200, |e| e.code.http_status().as_u16());
                        trace.response(status);
                        trace.end(trace::Outcome::Done);
                    }
                    return match done {
                        Ok(answer) => match seen.get() {
                            Some(key) => Ok((answer, key)),
                            None => Err(Failed::Unreachable(ConnectError::unavailable(
                                "The member's key wasn't seen.",
                            ))),
                        },
                        Err(e) => Err(classify(e)),
                    };
                }
            }
        }
        Err(Failed::Unreachable(last.unwrap_or_else(|| {
            ConnectError::unavailable("The search heard no address for the satellite.")
        })))
    }
}

/// One call's connection to a member: a new TCP connection to `address`,
/// TLS 1.3 with `tls`, then one HTTP/1.1 request on it. Its connect limit
/// covers the TCP connection only. The key the member showed
/// is recorded in the [`Seen`] that `tls` was made with.
#[derive(Clone)]
pub struct Transport {
    address: SocketAddr,
    connect: Duration,
    tls: Arc<rustls::ClientConfig>,
}

impl Transport {
    /// A connection to `address`, presenting `identity`, pinned to `expect`
    /// or, without it, recording the key the peer shows in the returned
    /// [`Seen`].
    pub fn new(
        address: SocketAddr,
        connect: Duration,
        identity: &Identity,
        expect: Option<KeyHash>,
    ) -> anyhow::Result<(Self, Seen)> {
        let (tls, seen) = identity.client_config(expect)?;
        Ok((
            Self {
                address,
                connect,
                tls,
            },
            seen,
        ))
    }
}

impl ClientTransport for Transport {
    type ResponseBody = Incoming;
    type Error = io::Error;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Incoming>, io::Error>> {
        let transport = self.clone();
        Box::pin(async move { transport.exchange(request).await })
    }
}

impl Transport {
    async fn exchange(self, mut request: Request<ClientBody>) -> io::Result<Response<Incoming>> {
        let limit = |what: &str| io::Error::new(io::ErrorKind::TimedOut, what.to_owned());
        let tcp = timeout(self.connect, TcpStream::connect(self.address))
            .await
            .map_err(|_| limit("connecting timed out"))??;
        let name = ServerName::from(self.address.ip());
        // The handshake runs under the call's deadline, as the answer does.
        let tls = TlsConnector::from(self.tls.clone())
            .connect(name, tcp)
            .await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(io::Error::other)?;
        tokio::spawn(async move {
            // Ends with the response's body, once `sender` is dropped.
            let _ = connection.await;
        });
        let path = request
            .uri()
            .path_and_query()
            .map_or_else(|| "/".to_owned(), |p| p.as_str().to_owned());
        *request.uri_mut() = path.parse().map_err(io::Error::other)?;
        request.headers_mut().insert(
            HOST,
            self.address.to_string().parse().map_err(io::Error::other)?,
        );
        sender.send_request(request).await.map_err(io::Error::other)
    }
}

/// Whether the call got as far as the member: anything but a transport
/// failure (refused, no route, the connect limit, a handshake that doesn't
/// show the pinned key), which the client reports as `unavailable` with its
/// cause attached. A member's own `unavailable` arrives without one.
fn connected(e: &ConnectError) -> bool {
    !(e.code == ErrorCode::Unavailable && e.source_arc().is_some())
}

/// A failed call as the member's refusal, or as no answer at all.
fn classify(e: ConnectError) -> Failed {
    if connected(&e) && e.code != ErrorCode::DeadlineExceeded {
        Failed::Refused(e)
    } else {
        Failed::Unreachable(e)
    }
}

/// The stream of a member's room, read by the listener (ADR 0046). Each
/// message is opened and put in order before it is handed on.
pub struct Monitor {
    messages: ServerStream<Incoming, PeerEnvelopeView<'static>>,
    group: Joined,
    peer_mac: String,
    sequence: Sequence,
}

impl Monitor {
    /// The next message in order. `Ok(None)` when the stream closes. A
    /// message that doesn't open, or whose number was read already, is no
    /// message and is skipped. Each read has [`IDLE`].
    pub async fn next(&mut self) -> Result<Option<PeerMonitorMessage>, Broke> {
        loop {
            let Some(item) = next_envelope(&mut self.messages).await? else {
                return Ok(None);
            };
            let Some(message) = open_monitor(&self.group, &self.peer_mac, &item) else {
                continue;
            };
            let opens = matches!(message.event, Some(Event::Started(_)));
            match self.sequence.check(&message.nonce, message.seq, opens) {
                Check::Take => return Ok(Some(message)),
                Check::Drop => continue,
                Check::Jump { expected, got } => return Err(Broke::Jump { expected, got }),
                Check::NotStarted => return Err(Broke::NotStarted),
            }
        }
    }
}

/// The stream of a member's microphone in a call, read by the call's media
/// (ADR 0037). Each message is opened and put in order before it is handed on.
pub struct CallAudio {
    messages: ServerStream<Incoming, PeerEnvelopeView<'static>>,
    group: Joined,
    peer_mac: String,
    sequence: Sequence,
}

impl CallAudio {
    /// The next message in order. `Ok(None)` when the stream closes. A
    /// message that doesn't open, or whose number was read already, is
    /// skipped. Each read has [`IDLE`].
    pub async fn next(&mut self) -> Result<Option<PeerCallAudioMessage>, Broke> {
        loop {
            let Some(item) = next_envelope(&mut self.messages).await? else {
                return Ok(None);
            };
            let Some(message) = open_call_audio(&self.group, &self.peer_mac, &item) else {
                continue;
            };
            // Any message may open a call's audio: it has no `started`.
            match self.sequence.check(&message.nonce, message.seq, true) {
                Check::Take => return Ok(Some(message)),
                Check::Drop => continue,
                Check::Jump { expected, got } => return Err(Broke::Jump { expected, got }),
                Check::NotStarted => return Err(Broke::NotStarted),
            }
        }
    }
}

/// The next envelope of a stream: `Ok(None)` when it closes, and each read
/// has [`IDLE`].
async fn next_envelope(
    messages: &mut ServerStream<Incoming, PeerEnvelopeView<'static>>,
) -> Result<Option<PeerEnvelope>, Broke> {
    match timeout(IDLE, messages.message::<PeerEnvelope>()).await {
        Err(_) => Err(Broke::Idle),
        Ok(Err(e)) => Err(Broke::Error(e)),
        Ok(Ok(None)) => Ok(None),
        Ok(Ok(Some(item))) => Ok(Some(item.to_owned_message())),
    }
}

/// Why a stream stopped being read before any `ended` message.
#[derive(Debug)]
pub enum Broke {
    /// No message within [`IDLE`].
    Idle,
    /// The call failed on the way, or the member refused it.
    Error(ConnectError),
    /// A number was skipped: a message went missing without a `gap`.
    Jump { expected: u64, got: u64 },
    /// The first message wasn't `started`.
    NotStarted,
}

impl Broke {
    /// The reason, in a sentence, for the log.
    pub fn reason(&self) -> String {
        match self {
            Self::Idle => format!("no message for {} s", IDLE.as_secs()),
            Self::Error(e) => e
                .message
                .clone()
                .unwrap_or_else(|| e.code.as_str().to_owned()),
            Self::Jump { expected, got } => format!("message {got} came where {expected} was due"),
            Self::NotStarted => "its first message wasn't started".to_owned(),
        }
    }

    /// The same, as the failure of a call that was to start the stream.
    fn into_failed(self) -> Failed {
        match self {
            Self::Error(e) => classify(e),
            Self::Jump { .. } | Self::NotStarted => Failed::BadAnswer,
            other => Failed::Unreachable(ConnectError::unavailable(other.reason())),
        }
    }
}

/// The message in an envelope a member's stream sent, opened. It must be
/// from the member that plays the room, in this group, for this stream.
pub fn open_monitor(
    group: &Joined,
    peer_mac: &str,
    envelope: &PeerEnvelope,
) -> Option<PeerMonitorMessage> {
    if !same_mac(&envelope.sender_mac, peer_mac) {
        return None;
    }
    envelope::open(group, Rpc::Monitor.answer(), envelope.into()).ok()
}

/// The message in an envelope a member's call audio sent, opened. It must be
/// from the member that plays the audio, in this group, for this stream.
pub fn open_call_audio(
    group: &Joined,
    peer_mac: &str,
    envelope: &PeerEnvelope,
) -> Option<PeerCallAudioMessage> {
    if !same_mac(&envelope.sender_mac, peer_mac) {
        return None;
    }
    envelope::open(group, Rpc::CallAudio.answer(), envelope.into()).ok()
}

/// The order of one stream's messages (ADR 0046, ADR 0037): the request's nonce
/// on each, and sequence numbers from 0 that rise by one. A message from
/// another stream, or a number already read, is dropped. A number that skips
/// is a broken link. The tag covers no position, so a recorded heartbeat could
/// otherwise hide a dead link.
#[derive(Debug)]
pub struct Sequence {
    nonce: Vec<u8>,
    next: u64,
}

/// What a message does to its stream.
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    /// The next message in order.
    Take,
    /// Another stream's, or one whose number was read already.
    Drop,
    /// A number past the next one.
    Jump { expected: u64, got: u64 },
    /// The first message may not open the stream.
    NotStarted,
}

impl Sequence {
    /// The sequence of the stream that answers the request with `nonce`.
    pub fn new(nonce: &[u8]) -> Self {
        Self {
            nonce: nonce.to_vec(),
            next: 0,
        }
    }

    /// Whether the message with `nonce` and number `seq` is the next one of
    /// the stream, and moves the sequence on when it is. `opens` says whether
    /// it may be the first: a baby monitor's must be `started`.
    pub fn check(&mut self, nonce: &[u8], seq: u64, opens: bool) -> Check {
        if nonce != self.nonce || seq < self.next {
            return Check::Drop;
        }
        if seq > self.next {
            return Check::Jump {
                expected: self.next,
                got: seq,
            };
        }
        if self.next == 0 && !opens {
            return Check::NotStarted;
        }
        self.next += 1;
        Check::Take
    }
}

/// The member's signed answer, opened. It must be from the member called,
/// in this group, for this call.
fn open_answer<Resp: Message>(
    group: &Joined,
    rpc: Rpc,
    peer_mac: &str,
    answer: &PeerEnvelope,
) -> Result<Resp, Failed> {
    if !same_mac(&answer.sender_mac, peer_mac) {
        return Err(Failed::BadAnswer);
    }
    envelope::open(group, rpc.answer(), answer.into()).map_err(|_| Failed::BadAnswer)
}

#[cfg(test)]
mod tests {
    use pinna_api::PeerHello;

    use super::*;
    use crate::group::seal::Key;

    const PEER: &str = "02:00:00:00:00:02";

    fn group(key: u8) -> Joined {
        Joined {
            id: "00112233445566778899aabbccddeeff".into(),
            key: Key::new([key; 32]),
            members: Vec::new(),
        }
    }

    fn opened(answer: &PeerEnvelope) -> Result<PeerHello, Failed> {
        open_answer(&group(1), Rpc::PutGroup, PEER, answer)
    }

    #[test]
    fn only_the_members_signed_answer_to_this_call_is_taken() {
        let body = PeerHello::default();
        let answer = envelope::seal(&group(1), PEER, Rpc::PutGroup.answer(), &body);
        assert_eq!(opened(&answer).unwrap(), body);
        // Its MAC in another form is still its MAC.
        let mut upper = answer.clone();
        upper.sender_mac = PEER.to_uppercase();
        let upper = envelope::seal(&group(1), &upper.sender_mac, Rpc::PutGroup.answer(), &body);
        assert!(opened(&upper).is_ok());

        // A wrong tag, an answer to another call, a call instead of an
        // answer, or another satellite's answer: none is an answer.
        for wrong in [
            envelope::seal(&group(2), PEER, Rpc::PutGroup.answer(), &body),
            envelope::seal(&group(1), PEER, Rpc::GetGroup.answer(), &body),
            envelope::seal(&group(1), PEER, Rpc::PutGroup.call(), &body),
            envelope::seal(
                &group(1),
                "02:00:00:00:00:03",
                Rpc::PutGroup.answer(),
                &body,
            ),
        ] {
            assert!(
                matches!(opened(&wrong), Err(Failed::BadAnswer)),
                "{wrong:?}"
            );
        }
    }

    #[test]
    fn a_member_is_called_at_its_first_ipv4_then_its_first_ipv6_address() {
        let found = Found {
            name: "kitchen".into(),
            host: "kitchen".into(),
            friendly_name: "Kitchen".into(),
            board: String::new(),
            mac: PEER.into(),
            version: String::new(),
            web_port: 8080,
            peer_port: Some(9001),
            url: String::new(),
            ipv4: vec![
                "192.168.1.20".parse().unwrap(),
                "192.168.1.21".parse().unwrap(),
            ],
            ipv6: vec!["fd00::20".parse().unwrap(), "fd00::21".parse().unwrap()],
            group: None,
            missed: 0,
        };
        assert_eq!(
            To::heard(&found).addresses,
            [
                "192.168.1.20:9001".parse::<SocketAddr>().unwrap(),
                "[fd00::20]:9001".parse().unwrap()
            ]
        );
    }

    const NONCE: [u8; 16] = [7; 16];

    fn message(nonce: &[u8], seq: u64, event: Event) -> PeerMonitorMessage {
        PeerMonitorMessage {
            nonce: nonce.to_vec(),
            seq,
            event: Some(event),
            ..Default::default()
        }
    }

    /// `message` checked by its stream's rules, as the monitor reads it.
    fn check(sequence: &mut Sequence, message: &PeerMonitorMessage) -> Check {
        let opens = matches!(message.event, Some(Event::Started(_)));
        sequence.check(&message.nonce, message.seq, opens)
    }

    fn started() -> Event {
        Event::Started(Box::default())
    }

    fn heartbeat() -> Event {
        Event::Heartbeat(Box::default())
    }

    #[test]
    fn a_stream_starts_with_started_and_takes_its_numbers_in_turn() {
        let mut sequence = Sequence::new(&NONCE);
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 0, heartbeat())),
            Check::NotStarted
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 0, started())),
            Check::Take
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 1, heartbeat())),
            Check::Take
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 2, Event::Audio(vec![0; 4]))),
            Check::Take
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 5, Event::Gap(1))),
            Check::Jump {
                expected: 3,
                got: 5
            }
        );
    }

    #[test]
    fn a_replayed_number_and_another_streams_message_are_dropped_without_moving_on() {
        let mut sequence = Sequence::new(&NONCE);
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 0, started())),
            Check::Take
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 1, heartbeat())),
            Check::Take
        );
        // A heartbeat recorded earlier, and one from another stream.
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 1, heartbeat())),
            Check::Drop
        );
        assert_eq!(
            check(&mut sequence, &message(&[8; 16], 2, heartbeat())),
            Check::Drop
        );
        assert_eq!(
            check(&mut sequence, &message(&NONCE, 2, heartbeat())),
            Check::Take
        );
    }

    #[test]
    fn an_envelope_opens_only_from_the_member_that_plays_the_room() {
        let body = PeerMonitorMessage {
            nonce: NONCE.to_vec(),
            ..Default::default()
        };
        let sealed = envelope::seal(&group(1), PEER, Rpc::Monitor.answer(), &body);
        assert_eq!(open_monitor(&group(1), PEER, &sealed), Some(body.clone()));
        // Another member's, another group's, another purpose's, or a
        // call's: none is a message of the stream.
        assert_eq!(open_monitor(&group(1), "02:00:00:00:00:03", &sealed), None);
        assert_eq!(open_monitor(&group(2), PEER, &sealed), None);
        let call = envelope::seal(&group(1), PEER, Rpc::Monitor.call(), &body);
        assert_eq!(open_monitor(&group(1), PEER, &call), None);
    }

    #[test]
    fn a_call_audio_stream_may_open_with_any_message_and_drops_replays() {
        // A call's audio has no `started`: its first message is audio.
        let mut sequence = Sequence::new(&NONCE);
        assert_eq!(sequence.check(&NONCE, 0, true), Check::Take);
        // Another stream's message, and the first number again.
        assert_eq!(sequence.check(&[8; 16], 1, true), Check::Drop);
        assert_eq!(sequence.check(&NONCE, 0, true), Check::Drop);
        assert_eq!(sequence.check(&NONCE, 1, true), Check::Take);
        assert_eq!(
            sequence.check(&NONCE, 3, true),
            Check::Jump {
                expected: 2,
                got: 3
            }
        );
    }
}
