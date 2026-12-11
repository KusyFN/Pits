//! One satellite's side of the dotdot bridge, without sockets or audio devices (ADR 0050).
//!
//! `pinnad` owns a [`Session`] for as long as the ChatGPT Dots assistant is on. It feeds in
//! what happens (the socket opened or closed, a text or binary message arrived, the owner
//! pressed the button, a microphone frame is ready, time passed) and drains what to do
//! ([`Session::poll_transmit`] for the socket, [`Session::poll_event`] for the ring, the
//! microphone and the speaker).
//!
//! The privacy rules live here, where tests reach them:
//!
//! - The microphone streams only during a call that this satellite started: a button press,
//!   the wake word or the dashboard armed it within [`SessionConfig::arm_window`]. A bridge
//!   that reports an active call on its own does not open the microphone.
//! - Never while muted, and never after the call ends, the link drops or a limit is hit. The
//!   uplink closes locally first; the bridge is told afterwards.
//! - The idle and maximum call limits are enforced here too, whatever the bridge is set to.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::protocol::{
    AudioFormat, AudioFrame, AudioFrameKind, ControlMessage, PROTOCOL_VERSION, SessionState,
    TriggerAction, TriggerSource, pcm16_rms,
};

/// Frames quieter than this don't count as conversation for the idle limit. dotdot's bridge
/// uses the same level for its own watchdog.
pub const ACTIVITY_RMS: f64 = 150.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// Sent in `hello`; the bridge only logs it.
    pub device_id: String,
    /// A call in which nobody speaks for this long ends.
    pub idle_timeout: Duration,
    /// A call ends after this long, whatever happens in it.
    pub max_call: Duration,
    /// How long a start may take: reaching the bridge, then the bridge opening the call.
    pub start_timeout: Duration,
    /// How long a local trigger allows the bridge to answer with an active call.
    pub arm_window: Duration,
    /// How often a ping goes to the bridge while the socket is open.
    pub ping_interval: Duration,
    /// The socket is considered dead after this long without any message from the bridge.
    pub liveness_timeout: Duration,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            device_id: "pinna".into(),
            idle_timeout: Duration::from_secs(90),
            max_call: Duration::from_secs(30 * 60),
            start_timeout: Duration::from_secs(20),
            arm_window: Duration::from_secs(30),
            // dotdot's satellite values: a ping every 20 s, dead after 55 s of silence.
            ping_interval: Duration::from_secs(20),
            liveness_timeout: Duration::from_secs(55),
        }
    }
}

/// What the ring shows for the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// Reaching the bridge, or the bridge opening the call.
    Connecting,
    /// The call is open and the Dot is listening.
    Listening,
    /// The Dot is talking.
    Speaking,
}

impl Phase {
    pub fn in_call(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Why a call ended. The text forms are what the dashboard and the logs show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    /// The owner ended it: button, dashboard or wake word.
    Local,
    /// The bridge ended it (the Dot hung up, or the bridge's own limits).
    Bridge(Option<String>),
    IdleTimeout,
    MaxDuration,
    /// The bridge didn't open the call in time.
    StartTimeout,
    /// The socket closed or went silent during the call.
    LinkLost,
    /// The assistant was turned off or replaced.
    Shutdown,
}

impl EndReason {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "ended",
            Self::Bridge(Some(r)) => r,
            Self::Bridge(None) => "ended by bridge",
            Self::IdleTimeout => "idle_timeout",
            Self::MaxDuration => "max_call_duration",
            Self::StartTimeout => "start_timeout",
            Self::LinkLost => "link_lost",
            Self::Shutdown => "shutdown",
        }
    }

    /// Whether the owner should see this as a failure rather than a normal end.
    pub fn is_failure(&self) -> bool {
        matches!(self, Self::StartTimeout | Self::LinkLost)
    }
}

/// What went wrong, sorted by what the owner can do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The ChatGPT sign-in on the server expired: sign in again there.
    LoginNeeded,
    /// The bridge isn't reachable or didn't answer.
    Unreachable,
    /// The bridge refused the token.
    TokenRejected,
    /// The bridge or its browser reported an error.
    Bridge,
    /// The bridge speaks another protocol version or another audio format: update dotdot or
    /// fix its `[pipewire]` settings. The satellite sends no audio to it.
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    /// The bridge's code (`auth_required`, `backend_unavailable`…) or a local one.
    pub code: String,
    pub message: String,
}

impl Failure {
    /// Classifies an `error` message from dotdot's bridge (`BackendError` codes in its
    /// `bridge/server.rs`).
    pub fn from_bridge(code: &str, message: &str) -> Self {
        let kind = match code {
            "auth_required" | "auth_expired" => FailureKind::LoginNeeded,
            "backend_unavailable" => FailureKind::Unreachable,
            _ => FailureKind::Bridge,
        };
        Self {
            kind,
            code: code.to_string(),
            message: message.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Show this phase on the ring.
    Phase(Phase),
    /// Open (`true`) or close (`false`) the microphone stream for the call.
    Uplink(bool),
    /// Play this PCM (16 kHz mono `s16le`) on the speaker.
    Downlink(Vec<u8>),
    /// Drop whatever is buffered for the speaker.
    FlushPlayback,
    /// The bridge asks for a named sound. dotdot sends none today.
    Earcon(String),
    /// The bridge answered `hello`; `backend` is its voice backend's name.
    Linked { backend: String },
    /// A call that was in progress, or being started, ended.
    Ended(EndReason),
    /// Something failed; the ring flashes the error and the dashboard shows it.
    Failed(Failure),
    /// A start is waiting for the link: connect now instead of after the backoff.
    ConnectNow,
    /// The socket stopped answering: close it and reconnect.
    DropLink,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Transmit {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Down,
    /// The socket is open and `hello` is sent; no `welcome` yet.
    Open,
    Ready,
}

#[derive(Debug)]
pub struct Session {
    cfg: SessionConfig,
    link: Link,
    link_since: Instant,
    last_rx: Instant,
    next_ping: Instant,
    muted: bool,
    phase: Phase,
    /// The bridge's view of the call, from `welcome` and `state`.
    bridge_state: SessionState,
    /// A local trigger allows an active call until then.
    armed_until: Option<Instant>,
    /// A start that waits for the link, with its source and deadline.
    pending_start: Option<(TriggerSource, Instant)>,
    /// When the call opened on the bridge; `None` outside a call.
    call_started: Option<Instant>,
    /// When the local start was asked for: the start timeout runs from here.
    start_asked: Option<Instant>,
    last_activity: Instant,
    uplink_open: bool,
    uplink_seq: u32,
    transmits: VecDeque<Transmit>,
    events: VecDeque<Event>,
}

impl Session {
    pub fn new(cfg: SessionConfig, muted: bool, now: Instant) -> Self {
        Self {
            cfg,
            link: Link::Down,
            link_since: now,
            last_rx: now,
            next_ping: now,
            muted,
            phase: Phase::Idle,
            bridge_state: SessionState::Idle,
            armed_until: None,
            pending_start: None,
            call_started: None,
            start_asked: None,
            last_activity: now,
            uplink_open: false,
            uplink_seq: 0,
            transmits: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_linked(&self) -> bool {
        self.link == Link::Ready
    }

    pub fn is_uplink_open(&self) -> bool {
        self.uplink_open
    }

    pub fn config(&self) -> &SessionConfig {
        &self.cfg
    }

    /// Takes new limits; they apply from the next tick.
    pub fn set_config(&mut self, cfg: SessionConfig) {
        self.cfg = cfg;
    }

    pub fn poll_transmit(&mut self) -> Option<Transmit> {
        self.transmits.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    // --- the socket ---------------------------------------------------------------------

    /// The WebSocket handshake succeeded: say `hello`.
    pub fn on_connected(&mut self, now: Instant) {
        self.link = Link::Open;
        self.link_since = now;
        self.last_rx = now;
        self.next_ping = now + self.cfg.ping_interval;
        self.send(ControlMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            device_id: self.cfg.device_id.clone(),
            muted: self.muted,
            audio_format: AudioFormat::default(),
        });
    }

    /// The socket closed, failed or was dropped. A call in progress ends here, at once.
    pub fn on_disconnected(&mut self, now: Instant) {
        self.link = Link::Down;
        self.link_since = now;
        self.bridge_state = SessionState::Idle;
        // Anything queued for the old socket is stale.
        self.transmits.clear();
        if self.call_started.is_some() {
            self.end_call(EndReason::LinkLost);
            self.fail(Failure {
                kind: FailureKind::Unreachable,
                code: "link_lost".into(),
                message: "The connection to the bridge closed during the call.".into(),
            });
        } else if let Some(asked) = self.start_asked
            && self.pending_start.is_none()
        {
            // A start was sent and the link died before the call opened: send it again once
            // the link is back, within the same deadline.
            self.pending_start = Some((TriggerSource::Button, asked + self.cfg.start_timeout));
            self.events.push_back(Event::ConnectNow);
        }
    }

    /// How long the link has been in its current state (up or down).
    pub fn link_age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.link_since)
    }

    pub fn on_text(&mut self, raw: &str, now: Instant) {
        self.last_rx = now;
        let Ok(msg) = ControlMessage::from_json(raw) else {
            // An unknown message from a newer bridge is not a reason to drop the call.
            return;
        };
        match msg {
            ControlMessage::Welcome {
                protocol_version,
                backend,
                session_state,
                audio_format,
            } => {
                if let Err(message) = check_compatible(protocol_version, &audio_format) {
                    self.refuse_bridge(message);
                    return;
                }
                self.link = Link::Ready;
                self.events.push_back(Event::Linked { backend });
                self.apply_bridge_state(session_state, None, now);
                if let Some((source, deadline)) = self.pending_start.take()
                    && now < deadline
                {
                    self.send(ControlMessage::Trigger {
                        action: TriggerAction::Start,
                        source,
                    });
                }
            }
            ControlMessage::State { state, reason } => {
                self.apply_bridge_state(state, reason, now);
            }
            ControlMessage::Error { code, message } => {
                self.fail(Failure::from_bridge(&code, &message));
            }
            ControlMessage::Earcon { name } => self.events.push_back(Event::Earcon(name)),
            ControlMessage::Ping { ts } => self.send(ControlMessage::Pong { ts }),
            ControlMessage::Pong { .. } => {}
            // Messages only a satellite sends.
            ControlMessage::Hello { .. }
            | ControlMessage::Trigger { .. }
            | ControlMessage::Mute { .. } => {}
        }
    }

    pub fn on_binary(&mut self, data: &[u8], now: Instant) {
        self.last_rx = now;
        if !self.phase.in_call() || self.call_started.is_none() {
            return;
        }
        let Ok(frame) = AudioFrame::decode(data) else {
            return;
        };
        if frame.kind != AudioFrameKind::Downlink {
            return;
        }
        if pcm16_rms(&frame.pcm) >= ACTIVITY_RMS {
            self.last_activity = now;
        }
        self.events.push_back(Event::Downlink(frame.pcm));
    }

    // --- the owner ----------------------------------------------------------------------

    /// Starts a call: the wake word, the button or the dashboard asked for one.
    /// Ignored during a call and while muted (the microphone is off).
    pub fn start_call(&mut self, source: TriggerSource, now: Instant) -> bool {
        if self.phase.in_call() {
            return false;
        }
        if self.muted {
            return false;
        }
        self.armed_until = Some(now + self.cfg.arm_window);
        self.start_asked = Some(now);
        self.last_activity = now;
        self.set_phase(Phase::Connecting);
        if self.link == Link::Ready {
            self.send(ControlMessage::Trigger {
                action: TriggerAction::Start,
                source,
            });
        } else {
            self.pending_start = Some((source, now + self.cfg.start_timeout));
            self.events.push_back(Event::ConnectNow);
        }
        true
    }

    /// Ends the call, or cancels a start. The microphone closes before the bridge hears of it.
    pub fn stop_call(&mut self, reason: EndReason) -> bool {
        if !self.phase.in_call() {
            return false;
        }
        let was_sent = self.call_started.is_some() || self.pending_start.is_none();
        self.end_call(reason);
        if was_sent && self.link == Link::Ready {
            self.send(ControlMessage::Trigger {
                action: TriggerAction::Stop,
                source: TriggerSource::Button,
            });
        }
        true
    }

    /// The action button: end a call, or start one.
    pub fn toggle(&mut self, source: TriggerSource, now: Instant) -> bool {
        if self.phase.in_call() {
            self.stop_call(EndReason::Local)
        } else {
            self.start_call(source, now)
        }
    }

    /// The microphone switch. Muting closes the uplink at once.
    pub fn set_muted(&mut self, muted: bool) {
        if self.muted == muted {
            return;
        }
        self.muted = muted;
        self.update_uplink();
        if self.link != Link::Down {
            self.send(ControlMessage::Mute { muted });
        }
    }

    /// A 20 ms microphone frame (`pcm_s16le`, 16 kHz mono). Sent only while the uplink is
    /// open; otherwise dropped here, so a late frame can never leak after a stop.
    pub fn on_mic_frame(&mut self, pcm: &[u8], now: Instant) {
        if !self.uplink_open || self.muted || self.link != Link::Ready {
            return;
        }
        if pcm16_rms(pcm) >= ACTIVITY_RMS {
            self.last_activity = now;
        }
        self.uplink_seq = self.uplink_seq.wrapping_add(1);
        let frame = AudioFrame {
            kind: AudioFrameKind::Uplink,
            seq: self.uplink_seq,
            pcm: pcm.to_vec(),
        };
        self.transmits.push_back(Transmit::Binary(frame.encode()));
    }

    // --- time ---------------------------------------------------------------------------

    pub fn on_tick(&mut self, now: Instant) {
        if self.link != Link::Down {
            if now.saturating_duration_since(self.last_rx) >= self.cfg.liveness_timeout {
                // The call limits below still apply: the call ends with the link.
                self.events.push_back(Event::DropLink);
            } else if now >= self.next_ping {
                self.next_ping = now + self.cfg.ping_interval;
                self.send(ControlMessage::Ping { ts: unix_seconds() });
            }
        }

        if let Some((_, deadline)) = self.pending_start
            && now >= deadline
        {
            self.pending_start = None;
            self.end_call(EndReason::StartTimeout);
            self.fail(Failure {
                kind: FailureKind::Unreachable,
                code: "bridge_unreachable".into(),
                message: "The bridge didn't answer in time.".into(),
            });
            return;
        }

        if self.call_started.is_none() {
            if let Some(asked) = self.start_asked
                && self.pending_start.is_none()
                && now.saturating_duration_since(asked) >= self.cfg.start_timeout
            {
                self.stop_call(EndReason::StartTimeout);
                self.fail(Failure {
                    kind: FailureKind::Bridge,
                    code: "start_timeout".into(),
                    message: "The bridge didn't open the call in time.".into(),
                });
            }
            return;
        }

        if let Some(started) = self.call_started
            && now.saturating_duration_since(started) >= self.cfg.max_call
        {
            self.stop_call(EndReason::MaxDuration);
        } else if now.saturating_duration_since(self.last_activity) >= self.cfg.idle_timeout {
            self.stop_call(EndReason::IdleTimeout);
        }
    }

    /// The next instant `on_tick` has something to do.
    pub fn next_wakeup(&self) -> Option<Instant> {
        let mut at: Option<Instant> = None;
        let mut consider = |t: Instant| at = Some(at.map_or(t, |a| a.min(t)));
        if self.link != Link::Down {
            consider(self.next_ping);
            consider(self.last_rx + self.cfg.liveness_timeout);
        }
        if let Some((_, deadline)) = self.pending_start {
            consider(deadline);
        }
        if let Some(asked) = self.start_asked
            && self.call_started.is_none()
        {
            consider(asked + self.cfg.start_timeout);
        }
        if let Some(started) = self.call_started {
            consider(started + self.cfg.max_call);
            consider(self.last_activity + self.cfg.idle_timeout);
        }
        at
    }

    /// The assistant is being turned off: end any call and tell the bridge.
    pub fn shutdown(&mut self) {
        self.stop_call(EndReason::Shutdown);
        self.pending_start = None;
    }

    // --- internals ----------------------------------------------------------------------

    fn apply_bridge_state(&mut self, state: SessionState, reason: Option<String>, now: Instant) {
        self.bridge_state = state;
        if state.is_active() {
            let armed = self.armed_until.is_some_and(|until| now <= until);
            if self.call_started.is_none() && !armed {
                // dotdot's rule: a call this satellite didn't ask for keeps the microphone
                // closed. It may be left over from a satellite that dropped off.
                return;
            }
            if self.call_started.is_none() && state != SessionState::Connecting {
                self.call_started = Some(now);
                self.start_asked = None;
                self.armed_until = None;
                self.last_activity = now;
            }
            self.set_phase(match state {
                SessionState::Speaking => Phase::Speaking,
                SessionState::Listening => Phase::Listening,
                _ => Phase::Connecting,
            });
            self.update_uplink();
            return;
        }
        // Idle or Error: the bridge has no call. End ours only if it was open or its start
        // reached the bridge; a start still waiting for the link (the `welcome` that comes
        // before it reports idle) goes on.
        let start_sent = self.start_asked.is_some() && self.pending_start.is_none();
        if self.phase.in_call() && (self.call_started.is_some() || start_sent) {
            let failed_start = self.call_started.is_none();
            self.end_call(EndReason::Bridge(reason.clone()));
            if state == SessionState::Error || (failed_start && reason.is_some()) {
                // A start the bridge refused arrives as `error` then `state: idle`
                // (`start_failed`); the error event already carried the details.
                if state == SessionState::Error {
                    self.fail(Failure {
                        kind: FailureKind::Bridge,
                        code: "bridge_error".into(),
                        message: reason.unwrap_or_else(|| "The bridge reported an error.".into()),
                    });
                }
            }
        }
    }

    fn end_call(&mut self, reason: EndReason) {
        let had_call = self.phase.in_call();
        self.call_started = None;
        self.start_asked = None;
        self.armed_until = None;
        self.pending_start = None;
        self.set_phase(Phase::Idle);
        self.update_uplink();
        // Uplink frames still queued for the socket must not go out after the end.
        self.transmits.retain(|t| !matches!(t, Transmit::Binary(_)));
        if had_call {
            self.events.push_back(Event::FlushPlayback);
            self.events.push_back(Event::Ended(reason));
        }
    }

    /// The bridge can't take this satellite's audio: no call on this link. A start that
    /// waited for it ends now, and the link is dropped; the next attempt waits the backoff.
    fn refuse_bridge(&mut self, message: String) {
        self.pending_start = None;
        if self.phase.in_call() {
            self.end_call(EndReason::LinkLost);
        }
        self.fail(Failure {
            kind: FailureKind::Incompatible,
            code: "incompatible".into(),
            message,
        });
        self.events.push_back(Event::DropLink);
    }

    fn fail(&mut self, failure: Failure) {
        self.events.push_back(Event::Failed(failure));
    }

    fn set_phase(&mut self, phase: Phase) {
        if self.phase != phase {
            self.phase = phase;
            self.events.push_back(Event::Phase(phase));
        }
    }

    fn update_uplink(&mut self) {
        let open = self.call_started.is_some()
            && matches!(self.phase, Phase::Listening | Phase::Speaking)
            && !self.muted;
        if open != self.uplink_open {
            self.uplink_open = open;
            self.events.push_back(Event::Uplink(open));
        }
    }

    fn send(&mut self, msg: ControlMessage) {
        self.transmits.push_back(Transmit::Text(msg.to_json()));
    }
}

fn unix_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Whether a bridge that said `welcome` with this version and audio format can carry this
/// satellite's calls. A `welcome` without `audio_format` means protocol 1's format, which
/// dotdot 0.1 sends. Anything else would play at the wrong speed or as noise.
pub fn check_compatible(protocol_version: u32, format: &AudioFormat) -> Result<(), String> {
    if protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "The bridge speaks protocol version {protocol_version}; this satellite speaks \
             version {PROTOCOL_VERSION}. Install a dotdot version that speaks version \
             {PROTOCOL_VERSION}."
        ));
    }
    let wanted = AudioFormat::default();
    if *format != wanted {
        return Err(format!(
            "The bridge sends {} at {} Hz, {} channel(s), {} ms frames; this satellite needs \
             {} at {} Hz, {} channel, {} ms. Set [pipewire] in dotdot's config.local.toml \
             back to sample_rate = {}, channels = {}, frame_ms = {}.",
            format.encoding,
            format.sample_rate,
            format.channels,
            format.frame_ms,
            wanted.encoding,
            wanted.sample_rate,
            wanted.channels,
            wanted.frame_ms,
            wanted.sample_rate,
            wanted.channels,
            wanted.frame_ms,
        ));
    }
    Ok(())
}
