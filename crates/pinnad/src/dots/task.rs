//! The link to the dotdot bridge and the call on it (ADR 0050).
//!
//! One task, for as long as `pinnad` runs. While ChatGPT Dots is off it only waits for the
//! settings to change. While it is on, it keeps one WebSocket open to the bridge,
//! reconnecting with a growing wait, and drives a `pinna_dots::Session` with it:
//!
//! - the socket's messages go in, and what the session sends goes out;
//! - while the session's uplink is open, the task subscribes to the microphone tap and
//!   hands each 20 ms frame to the session, which sends it or drops it;
//! - the session's downlink audio goes to the speaker's live lane, which buffers it as a
//!   call between satellites does (`LiveBuffer::CALL`, 60 to 200 ms).
//!
//! A change of address or token ends the call and starts a new link. Turning ChatGPT Dots
//! off ends the call and closes the link.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures::{SinkExt, StreamExt};
use pinna_audio::live::{LiveBuffer, LiveHandle};
use pinna_dots::{Backoff, EndReason, Event, Phase, Session, Transmit};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

use super::config::{DotsFile, LinkSettings};
use super::link::{self, ConnectError};
use super::{Command, Dots, ErrorKind, LastError, Link, Note, Status, TestResult};
use crate::call::tap::{CallSubscriber, Item};
use crate::voice::Input;

/// The first wait after a failed connection; it doubles up to the owner's maximum.
const RECONNECT_INITIAL: Duration = Duration::from_secs(1);
/// How long a round-trip check waits for the bridge's pong.
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Deps {
    pub dots: Arc<Dots>,
    /// The speaker's live lane; `None` on a computer without a speaker.
    pub live: Option<LiveHandle>,
    pub brain: mpsc::Sender<Input>,
    /// Sent in `hello`: the satellite's name, which the bridge logs.
    pub device_id: String,
}

pub async fn run(deps: Deps) {
    let Some(mut commands) = deps.dots.take_receiver() else {
        tracing::error!("dots: the task started twice");
        return;
    };
    let mut settings = deps.dots.subscribe_settings();
    let mut status = Status::default();
    loop {
        let file = settings.borrow_and_update().clone();
        match file.link() {
            None => {
                status.link = Link::Off;
                status.backend.clear();
                status.retry_at = None;
                deps.dots.publish(status.clone());
                // Off: answer commands until the settings change.
                loop {
                    tokio::select! {
                        changed = settings.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            break;
                        }
                        cmd = commands.recv() => match cmd {
                            None => return,
                            Some(cmd) => refuse_while_off(cmd, &file),
                        },
                    }
                }
            }
            Some(link) => {
                let mut runner = Runner::new(&deps, link, &mut status);
                if !runner.run(&mut commands, &mut settings).await {
                    return;
                }
            }
        }
    }
}

fn refuse_while_off(cmd: Command, file: &DotsFile) {
    match cmd {
        Command::Test(reply) => {
            let message = if file.enabled {
                "Enter the bridge's address and token."
            } else {
                "ChatGPT Dots is off."
            };
            let _ = reply.send(TestResult::Failed(error(
                ErrorKind::Settings,
                "off",
                message,
            )));
        }
        Command::Start(_) => tracing::info!("dots: no call: ChatGPT Dots is off"),
        Command::Stop | Command::Mute(_) => {}
    }
}

fn error(kind: ErrorKind, code: &str, message: &str) -> LastError {
    LastError {
        kind,
        code: code.into(),
        message: message.into(),
        at: SystemTime::now(),
    }
}

/// Why the link ended.
enum LinkEnd {
    /// The settings changed: start over with the new ones.
    Settings,
    /// `pinnad` is stopping: the channels closed.
    Exit,
    /// The socket failed or the bridge stopped answering: reconnect.
    Lost(String),
}

struct Runner<'a> {
    deps: &'a Deps,
    link: LinkSettings,
    status: &'a mut Status,
    session: Session,
    backoff: Backoff,
    mic: Option<CallSubscriber>,
    live_open: bool,
    test: Option<(Instant, oneshot::Sender<TestResult>)>,
}

impl<'a> Runner<'a> {
    fn new(deps: &'a Deps, link: LinkSettings, status: &'a mut Status) -> Self {
        let session = Session::new(
            link.session(&deps.device_id),
            deps.dots.is_muted(),
            Instant::now(),
        );
        let backoff = Backoff::new(RECONNECT_INITIAL, link.reconnect_max);
        Runner {
            deps,
            link,
            status,
            session,
            backoff,
            mic: None,
            live_open: false,
            test: None,
        }
    }

    /// Runs this link until the settings change (true) or `pinnad` stops (false).
    async fn run(
        &mut self,
        commands: &mut mpsc::Receiver<Command>,
        settings: &mut watch::Receiver<DotsFile>,
    ) -> bool {
        loop {
            self.set_link(Link::Connecting, None);
            let connected = tokio::select! {
                r = link::connect(&self.link.endpoint, &self.link.token) => Some(r),
                changed = settings.changed() => {
                    if changed.is_err() { return false; }
                    if self.settings_still_apply(settings) { None } else {
                        self.end_link(EndReason::Shutdown);
                        return true;
                    }
                }
            };
            let Some(connected) = connected else { continue };
            let lasted = match connected {
                Ok(socket) => {
                    let since = Instant::now();
                    self.status.last_connected = Some(SystemTime::now());
                    tracing::info!(bridge = %self.link.endpoint, "dots: connected");
                    match self.pump(socket, commands, settings).await {
                        LinkEnd::Exit => return false,
                        LinkEnd::Settings => return true,
                        LinkEnd::Lost(why) => {
                            tracing::warn!("dots: link lost: {why}");
                            since.elapsed()
                        }
                    }
                }
                Err(e) => {
                    self.connect_failed(&e);
                    Duration::ZERO
                }
            };
            self.session.on_disconnected(Instant::now());
            self.drain();
            self.backoff.connection_ended(lasted);
            match self.wait(commands, settings).await {
                Some(LinkEnd::Exit) => return false,
                Some(LinkEnd::Settings) => return true,
                Some(LinkEnd::Lost(_)) | None => {}
            }
        }
    }

    /// Whether a settings change leaves this link as it is (only limits changed).
    fn settings_still_apply(&mut self, settings: &mut watch::Receiver<DotsFile>) -> bool {
        let file = settings.borrow_and_update().clone();
        match file.link() {
            Some(next) if next.same_link(&self.link) => {
                self.session.set_config(next.session(&self.deps.device_id));
                self.backoff = Backoff::new(RECONNECT_INITIAL, next.reconnect_max);
                self.link = next;
                true
            }
            _ => false,
        }
    }

    fn connect_failed(&mut self, e: &ConnectError) {
        tracing::warn!(bridge = %self.link.endpoint, "dots: {e}");
        let (kind, code) = match e {
            ConnectError::Settings(_) => (ErrorKind::Settings, "plain_text_public"),
            ConnectError::TokenRejected => (ErrorKind::TokenRejected, "unauthorized"),
            ConnectError::Tls(_) => (ErrorKind::Unreachable, "tls"),
            ConnectError::Resolve(_)
            | ConnectError::Unreachable(_)
            | ConnectError::Timeout
            | ConnectError::Handshake(_) => (ErrorKind::Unreachable, "unreachable"),
        };
        self.status.last_error = Some(error(kind, code, &e.to_string()));
        if let Some((_, reply)) = self.test.take() {
            let _ = reply.send(TestResult::Failed(error(kind, code, &e.to_string())));
        }
    }

    /// Waits before the next attempt. A start or a test cuts the wait short.
    async fn wait(
        &mut self,
        commands: &mut mpsc::Receiver<Command>,
        settings: &mut watch::Receiver<DotsFile>,
    ) -> Option<LinkEnd> {
        let jitter = Duration::from_millis(fastrand::u64(0..=500));
        let until = (self.link.reconnect || self.session.phase().in_call())
            .then(|| Instant::now() + self.backoff.next_delay() + jitter);
        self.set_link(Link::Waiting, until);
        loop {
            let sleep = async {
                match until {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            };
            let tick = self.session.next_wakeup();
            tokio::select! {
                _ = sleep => return None,
                _ = sleep_until(tick) => {
                    self.session.on_tick(Instant::now());
                    self.drain();
                }
                changed = settings.changed() => {
                    if changed.is_err() { return Some(LinkEnd::Exit); }
                    if !self.settings_still_apply(settings) {
                        self.end_link(EndReason::Shutdown);
                        return Some(LinkEnd::Settings);
                    }
                }
                cmd = commands.recv() => {
                    let Some(cmd) = cmd else { return Some(LinkEnd::Exit) };
                    let connect_now = matches!(cmd, Command::Start(_) | Command::Test(_));
                    self.command(cmd);
                    self.drain();
                    if connect_now {
                        self.backoff.reset();
                        return None;
                    }
                }
            }
        }
    }

    async fn pump(
        &mut self,
        socket: link::Socket,
        commands: &mut mpsc::Receiver<Command>,
        settings: &mut watch::Receiver<DotsFile>,
    ) -> LinkEnd {
        let (mut sink, mut stream) = socket.split();
        self.session.on_connected(Instant::now());
        self.set_link(Link::Connecting, None);
        let end = loop {
            if let Err(e) = self.flush(&mut sink).await {
                break LinkEnd::Lost(e);
            }
            if self.drain() {
                break LinkEnd::Lost("the bridge stopped answering".into());
            }
            let tick = self.session.next_wakeup();
            let test_deadline = self.test.as_ref().map(|(at, _)| *at + TEST_TIMEOUT);
            tokio::select! {
                msg = stream.next() => match msg {
                    None => break LinkEnd::Lost("the bridge closed the connection".into()),
                    Some(Err(e)) => break LinkEnd::Lost(e.to_string()),
                    Some(Ok(Message::Text(t))) => {
                        self.session.on_text(t.as_str(), Instant::now());
                    }
                    Some(Ok(Message::Binary(b))) => self.session.on_binary(&b, Instant::now()),
                    Some(Ok(Message::Pong(_))) => self.test_answered(),
                    Some(Ok(Message::Close(_))) => {
                        break LinkEnd::Lost("the bridge closed the connection".into());
                    }
                    Some(Ok(_)) => {}
                },
                frame = next_frame(&mut self.mic) => match frame {
                    Some(Item::Audio(samples)) => {
                        self.session.on_mic_frame(&le_bytes(&samples), Instant::now());
                    }
                    Some(Item::Gap(_)) => {}
                    // Another subscriber took the tap; the session decides on the next event.
                    None => self.mic = None,
                },
                cmd = commands.recv() => {
                    let Some(cmd) = cmd else { break LinkEnd::Exit };
                    if let Command::Test(reply) = cmd {
                        if let Err(e) = sink.send(Message::Ping(Vec::new().into())).await {
                            let _ = reply.send(TestResult::Failed(error(
                                ErrorKind::Unreachable, "link_lost", &e.to_string())));
                            break LinkEnd::Lost(e.to_string());
                        }
                        self.test = Some((Instant::now(), reply));
                    } else {
                        self.command(cmd);
                    }
                }
                _ = sleep_until(tick) => self.session.on_tick(Instant::now()),
                _ = sleep_until(test_deadline) => {
                    if let Some((_, reply)) = self.test.take() {
                        let _ = reply.send(TestResult::Failed(error(
                            ErrorKind::Unreachable, "no_pong",
                            "The bridge didn't answer the check within 5 seconds.")));
                    }
                }
                changed = settings.changed() => {
                    if changed.is_err() { break LinkEnd::Exit; }
                    if !self.settings_still_apply(settings) {
                        self.end_link(EndReason::Shutdown);
                        let _ = self.flush(&mut sink).await;
                        break LinkEnd::Settings;
                    }
                }
            }
        };
        let _ = sink.send(Message::Close(None)).await;
        if let Some((_, reply)) = self.test.take() {
            let _ = reply.send(TestResult::Failed(error(
                ErrorKind::Unreachable,
                "link_lost",
                "The connection closed during the check.",
            )));
        }
        end
    }

    fn test_answered(&mut self) {
        if let Some((sent, reply)) = self.test.take() {
            let _ = reply.send(TestResult::Ok {
                backend: self.status.backend.clone(),
                round_trip_ms: sent.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
            });
        }
    }

    fn command(&mut self, cmd: Command) {
        let now = Instant::now();
        match cmd {
            Command::Start(source) => {
                if !self.session.start_call(source, now) {
                    tracing::info!("dots: no call: one is in progress or the microphones are off");
                }
            }
            Command::Stop => {
                self.session.stop_call(EndReason::Local);
            }
            Command::Mute(muted) => self.session.set_muted(muted),
            Command::Test(reply) => {
                // Not connected: the wait ends and a connection attempt answers it.
                self.test = Some((now, reply));
            }
        }
    }

    /// Sends what the session queued.
    async fn flush<S>(&mut self, sink: &mut S) -> Result<(), String>
    where
        S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    {
        while let Some(t) = self.session.poll_transmit() {
            let msg = match t {
                Transmit::Text(s) => Message::Text(s.into()),
                Transmit::Binary(b) => Message::Binary(b.into()),
            };
            sink.feed(msg).await.map_err(|e| e.to_string())?;
        }
        sink.flush().await.map_err(|e| e.to_string())
    }

    /// Acts on the session's events. Returns true when the link must be dropped.
    fn drain(&mut self) -> bool {
        let mut drop_link = false;
        while let Some(event) = self.session.poll_event() {
            match event {
                Event::Phase(phase) => self.phase(phase),
                Event::Uplink(true) => {
                    self.mic = Some(self.deps.dots.tap.subscribe());
                    tracing::info!("dots: microphone streaming to the bridge");
                }
                Event::Uplink(false) => {
                    if self.mic.take().is_some() {
                        tracing::info!("dots: microphone closed");
                    }
                }
                Event::Downlink(pcm) => {
                    if let Some(live) = &self.deps.live {
                        live.push(i16_samples(&pcm));
                    }
                }
                Event::FlushPlayback => {
                    if let Some(live) = &self.deps.live {
                        live.reset();
                    }
                }
                Event::Earcon(name) => tracing::debug!("dots: the bridge asked for {name:?}"),
                Event::Linked { backend } => {
                    tracing::info!(%backend, "dots: bridge ready");
                    self.status.backend = backend;
                    self.set_link(Link::Connected, None);
                    if self
                        .test
                        .as_ref()
                        .is_some_and(|(at, _)| at.elapsed() < TEST_TIMEOUT)
                    {
                        // A test that waited for the connection: the welcome is its answer.
                        self.test_answered();
                    }
                }
                Event::Ended(reason) => {
                    tracing::info!(reason = reason.as_str(), "dots: call ended");
                    self.status.call_since = None;
                    self.note(Note::Ended {
                        reason: reason.as_str().to_string(),
                        failed: reason.is_failure(),
                    });
                }
                Event::Failed(f) => {
                    tracing::warn!(code = %f.code, "dots: {}", f.message);
                    let kind = ErrorKind::from(f.kind);
                    self.status.last_error = Some(error(kind, &f.code, &f.message));
                    self.note(Note::Failed(kind));
                }
                Event::ConnectNow => {}
                Event::DropLink => drop_link = true,
            }
        }
        self.deps.dots.publish(self.status.clone());
        drop_link
    }

    fn phase(&mut self, phase: Phase) {
        let live = self.deps.live.as_ref();
        if phase.in_call() && !self.live_open {
            if let Some(l) = live {
                l.open_with(LiveBuffer::CALL);
            }
            self.live_open = true;
        } else if !phase.in_call() && self.live_open {
            if let Some(l) = live {
                l.close();
            }
            self.live_open = false;
        }
        if matches!(phase, Phase::Listening | Phase::Speaking) && self.status.call_since.is_none() {
            self.status.call_since = Some(SystemTime::now());
            // A call opened: an earlier failure no longer describes the link.
            self.status.last_error = None;
        }
        self.status.phase = phase;
        self.note(Note::Phase(phase));
    }

    /// Ends the call before the link goes away, and tells the bridge if it still can.
    fn end_link(&mut self, reason: EndReason) {
        self.session.stop_call(reason);
        self.drain();
    }

    fn set_link(&mut self, link: Link, retry_at: Option<Instant>) {
        self.status.link = link;
        self.status.retry_at = retry_at;
        if link != Link::Connected {
            self.status.backend.clear();
        }
        self.deps.dots.publish(self.status.clone());
    }

    fn note(&self, note: Note) {
        // try_send: the audio path never waits for the Brain. A lost note only delays the
        // ring until the next one.
        if self.deps.brain.try_send(Input::Dots(note)).is_err() {
            tracing::debug!("dots: the Brain's queue is full; a note was dropped");
        }
    }
}

async fn next_frame(mic: &mut Option<CallSubscriber>) -> Option<Item> {
    match mic.as_mut() {
        Some(m) => m.recv().await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t.into()).await,
        None => std::future::pending().await,
    }
}

fn le_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn i16_samples(pcm: &[u8]) -> Vec<i16> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_round_trip_through_little_endian_bytes() {
        let s = vec![0i16, 1, -1, i16::MAX, i16::MIN];
        assert_eq!(i16_samples(&le_bytes(&s)), s);
    }
}
