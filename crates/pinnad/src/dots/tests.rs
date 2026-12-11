//! The connection task against a stand-in dotdot bridge on loopback (ADR 0050).
//!
//! The stand-in checks the bearer token as dotdot does (401 otherwise), records every
//! message, and lets a test send the bridge's side. No microphone or speaker: the test
//! feeds the tap directly, and the live lane is absent.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pinna_dots::Phase;
use pinna_dots::protocol::{AudioFrame, AudioFrameKind, ControlMessage, TriggerAction};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use super::config::{Edit, TokenEdit};
use super::task::{Deps, Timing, run};
use super::{Dots, ErrorKind, Link, Note, TestResult};
use crate::voice::Input;

const TOKEN: &str = "test-token-0123456789";
const WAIT: Duration = Duration::from_secs(5);

/// What the stand-in bridge saw on one connection.
enum Seen {
    Text(ControlMessage),
    Uplink(AudioFrame),
    Closed,
}

struct Bridge {
    port: u16,
    /// One receiver of what the bridge saw, and one sender to the satellite, per connection.
    connections: mpsc::Receiver<(mpsc::Receiver<Seen>, mpsc::Sender<Message>)>,
}

async fn bridge() -> Bridge {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (conn_tx, connections) = mpsc::channel(8);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let conn_tx = conn_tx.clone();
            tokio::spawn(async move {
                // The error type is tungstenite's handshake callback signature, not ours.
                #[allow(clippy::result_large_err)]
                let check = |req: &Request, resp: Response| {
                    let ok = req
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        == Some(&format!("Bearer {TOKEN}"));
                    if ok {
                        Ok(resp)
                    } else {
                        let mut err = ErrorResponse::new(Some("unauthorized".into()));
                        *err.status_mut() = StatusCode::UNAUTHORIZED;
                        Err(err)
                    }
                };
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, check).await else {
                    return;
                };
                let (mut sink, mut source) = ws.split();
                let (seen_tx, seen_rx) = mpsc::channel(256);
                let (out_tx, mut out_rx) = mpsc::channel::<Message>(64);
                if conn_tx.send((seen_rx, out_tx)).await.is_err() {
                    return;
                }
                loop {
                    tokio::select! {
                        out = out_rx.recv() => match out {
                            Some(m) => { if sink.send(m).await.is_err() { break; } }
                            // The test dropped the sender: the bridge "crashes".
                            None => break,
                        },
                        msg = source.next() => match msg {
                            Some(Ok(Message::Text(t))) => {
                                let m = ControlMessage::from_json(t.as_str()).unwrap();
                                let _ = seen_tx.send(Seen::Text(m)).await;
                            }
                            Some(Ok(Message::Binary(b))) => {
                                let f = AudioFrame::decode(&b).unwrap();
                                let _ = seen_tx.send(Seen::Uplink(f)).await;
                            }
                            Some(Ok(Message::Ping(p))) => { let _ = sink.send(Message::Pong(p)).await; }
                            Some(Ok(_)) => {}
                            Some(Err(_)) | None => break,
                        },
                    }
                }
                let _ = seen_tx.send(Seen::Closed).await;
            });
        }
    });
    Bridge { port, connections }
}

struct Satellite {
    dots: Arc<Dots>,
    notes: mpsc::Receiver<Input>,
    _dir: tempfile::TempDir,
}

fn satellite() -> Satellite {
    satellite_with(Timing::default())
}

/// A satellite whose task runs with `timing`.
fn satellite_with(timing: Timing) -> Satellite {
    let sat = idle_satellite();
    let notes = spawn_task(&sat.dots, timing);
    Satellite { notes, ..sat }
}

/// A satellite whose task hasn't started: its queue fills and nobody takes from it.
fn idle_satellite() -> Satellite {
    let dir = tempfile::tempdir().unwrap();
    let dots = Arc::new(Dots::open(&dir.path().join("settings.toml"), 0.0));
    Satellite {
        dots,
        notes: mpsc::channel(1).1,
        _dir: dir,
    }
}

fn spawn_task(dots: &Arc<Dots>, timing: Timing) -> mpsc::Receiver<Input> {
    let (brain, notes) = mpsc::channel(256);
    tokio::spawn(run(Deps {
        dots: dots.clone(),
        live: None,
        brain,
        device_id: "test".into(),
        timing,
    }));
    notes
}

fn turn_on(dots: &Dots, port: u16, token: &str) {
    let revision = dots.settings().revision;
    dots.edit(Edit {
        revision,
        enabled: true,
        url: format!("ws://127.0.0.1:{port}/ws"),
        token: TokenEdit::Set(pinna_http::Secret::new(token)),
        wake_word: "hey_dot".into(),
        action_button: true,
        idle_timeout_s: 90,
        max_call_s: 1800,
        reconnect: true,
        reconnect_max_s: 5,
    })
    .unwrap();
}

async fn next_text(seen: &mut mpsc::Receiver<Seen>) -> ControlMessage {
    loop {
        match tokio::time::timeout(WAIT, seen.recv())
            .await
            .expect("bridge saw nothing")
        {
            Some(Seen::Text(m)) if !matches!(m, ControlMessage::Ping { .. }) => return m,
            Some(Seen::Text(_)) | Some(Seen::Uplink(_)) => {}
            Some(Seen::Closed) | None => panic!("the connection closed"),
        }
    }
}

async fn next_uplink(seen: &mut mpsc::Receiver<Seen>) -> AudioFrame {
    loop {
        match tokio::time::timeout(WAIT, seen.recv())
            .await
            .expect("no uplink")
        {
            Some(Seen::Uplink(f)) => return f,
            Some(Seen::Text(_)) => {}
            Some(Seen::Closed) | None => panic!("the connection closed"),
        }
    }
}

/// Nothing but control messages for `for_how_long`: no audio left the satellite.
async fn no_uplink(seen: &mut mpsc::Receiver<Seen>, for_how_long: Duration) {
    let deadline = tokio::time::Instant::now() + for_how_long;
    while let Ok(item) = tokio::time::timeout_at(deadline, seen.recv()).await {
        if let Some(Seen::Uplink(_)) = item {
            panic!("audio was sent");
        }
    }
}

async fn wait_for(dots: &Dots, what: &str, f: impl Fn(&super::Status) -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f(&dots.status()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {:?}",
            dots.status()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn welcome(out: &mpsc::Sender<Message>) {
    let w = r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle"}"#;
    out.send(Message::Text(w.into())).await.unwrap();
}

async fn state(out: &mpsc::Sender<Message>, state: &str) {
    let m = format!(r#"{{"type":"state","state":"{state}"}}"#);
    out.send(Message::Text(m.into())).await.unwrap();
}

fn speak(dots: &Dots) {
    dots.tap.frame(&[3000i16; 320]);
}

/// Connects, answers the hello, and returns the connection's channels.
async fn linked(
    sat: &Satellite,
    bridge: &mut Bridge,
) -> (mpsc::Receiver<Seen>, mpsc::Sender<Message>) {
    turn_on(&sat.dots, bridge.port, TOKEN);
    let (mut seen, out) = tokio::time::timeout(WAIT, bridge.connections.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Hello { muted: false, .. }
    ));
    welcome(&out).await;
    wait_for(&sat.dots, "connected", |s| s.link == Link::Connected).await;
    (seen, out)
}

#[tokio::test]
async fn a_wrong_token_is_reported_as_rejected() {
    let bridge = bridge().await;
    let sat = satellite();
    turn_on(&sat.dots, bridge.port, "wrong-token");
    wait_for(&sat.dots, "the rejection", |s| {
        s.last_error
            .as_ref()
            .is_some_and(|e| e.kind == ErrorKind::TokenRejected)
    })
    .await;
    assert_ne!(sat.dots.status().link, Link::Connected);
}

#[tokio::test]
async fn a_call_streams_the_microphone_only_while_open_and_unmuted() {
    let mut bridge = bridge().await;
    let sat = satellite();
    let (mut seen, out) = linked(&sat, &mut bridge).await;

    // Before the call: the tap has no subscriber and nothing is sent.
    speak(&sat.dots);
    no_uplink(&mut seen, Duration::from_millis(200)).await;

    assert!(sat.dots.start(pinna_dots::TriggerSource::WakeWord).is_ok());
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Trigger {
            action: TriggerAction::Start,
            ..
        }
    ));
    // The bridge is still opening the call: no audio yet.
    speak(&sat.dots);
    no_uplink(&mut seen, Duration::from_millis(200)).await;

    state(&out, "listening").await;
    wait_for(&sat.dots, "listening", |s| s.phase == Phase::Listening).await;
    speak(&sat.dots);
    let frame = next_uplink(&mut seen).await;
    assert_eq!(frame.kind, AudioFrameKind::Uplink);
    assert_eq!(frame.pcm.len(), 640);
    assert_eq!(&frame.pcm[..2], &3000i16.to_le_bytes());

    // Mute: the bridge hears of it and no more audio goes out.
    sat.dots.set_muted(true);
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Mute { muted: true }
    ));
    speak(&sat.dots);
    no_uplink(&mut seen, Duration::from_millis(200)).await;
    sat.dots.set_muted(false);
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Mute { muted: false }
    ));
    speak(&sat.dots);
    next_uplink(&mut seen).await;

    // Stop: the bridge gets the stop and nothing after it.
    sat.dots.stop();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Trigger {
            action: TriggerAction::Stop,
            ..
        }
    ));
    wait_for(&sat.dots, "idle", |s| s.phase == Phase::Idle).await;
    speak(&sat.dots);
    no_uplink(&mut seen, Duration::from_millis(200)).await;
}

#[tokio::test]
async fn a_second_start_during_a_call_sends_nothing() {
    let mut bridge = bridge().await;
    let sat = satellite();
    let (mut seen, out) = linked(&sat, &mut bridge).await;
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    next_text(&mut seen).await;
    state(&out, "listening").await;
    wait_for(&sat.dots, "listening", |s| s.phase == Phase::Listening).await;
    sat.dots.start(pinna_dots::TriggerSource::WakeWord).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(item)) = tokio::time::timeout_at(deadline, seen.recv()).await {
        if let Seen::Text(ControlMessage::Trigger { .. }) = item {
            panic!("a second trigger went to the bridge");
        }
    }
}

#[tokio::test]
async fn a_bridge_crash_ends_the_call_and_the_satellite_reconnects() {
    let mut bridge = bridge().await;
    let mut sat = satellite();
    let (mut seen, out) = linked(&sat, &mut bridge).await;
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    next_text(&mut seen).await;
    state(&out, "speaking").await;
    wait_for(&sat.dots, "speaking", |s| s.phase == Phase::Speaking).await;

    drop(out);
    wait_for(&sat.dots, "the end of the call", |s| s.phase == Phase::Idle).await;
    let mut ended = None;
    while let Ok(Some(input)) =
        tokio::time::timeout(Duration::from_millis(500), sat.notes.recv()).await
    {
        if let Input::Dots(Note::Ended { reason, failed }) = input {
            ended = Some((reason, failed));
            break;
        }
    }
    assert_eq!(ended, Some(("link_lost".to_string(), true)));
    speak(&sat.dots);

    // The satellite comes back by itself, without a call.
    let (mut seen2, out2) =
        tokio::time::timeout(Duration::from_secs(10), bridge.connections.recv())
            .await
            .expect("no reconnection")
            .unwrap();
    assert!(matches!(
        next_text(&mut seen2).await,
        ControlMessage::Hello { .. }
    ));
    welcome(&out2).await;
    wait_for(&sat.dots, "reconnected", |s| s.link == Link::Connected).await;
    no_uplink(&mut seen2, Duration::from_millis(200)).await;
}

#[tokio::test]
async fn the_check_measures_a_round_trip() {
    let mut bridge = bridge().await;
    let sat = satellite();
    let (_seen, _out) = linked(&sat, &mut bridge).await;
    let (tx, rx) = oneshot::channel();
    sat.dots.test(tx);
    match tokio::time::timeout(WAIT, rx).await.unwrap().unwrap() {
        TestResult::Ok { backend, .. } => assert_eq!(backend, "chatgpt-dot-call"),
        TestResult::Failed(e) => panic!("check failed: {e:?}"),
    }
}

#[tokio::test]
async fn turning_off_ends_the_call_and_closes_the_link() {
    let mut bridge = bridge().await;
    let sat = satellite();
    let (mut seen, out) = linked(&sat, &mut bridge).await;
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    next_text(&mut seen).await;
    state(&out, "listening").await;
    wait_for(&sat.dots, "listening", |s| s.phase == Phase::Listening).await;

    let mut file = sat.dots.settings();
    file.enabled = false;
    sat.dots
        .edit(Edit {
            revision: file.revision,
            enabled: false,
            url: file.url.clone(),
            token: TokenEdit::Keep,
            wake_word: file.wake_word.clone(),
            action_button: file.action_button,
            idle_timeout_s: file.idle_timeout_s,
            max_call_s: file.max_call_s,
            reconnect: file.reconnect,
            reconnect_max_s: file.reconnect_max_s,
        })
        .unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Trigger {
            action: TriggerAction::Stop,
            ..
        }
    ));
    loop {
        match tokio::time::timeout(WAIT, seen.recv()).await.unwrap() {
            Some(Seen::Closed) | None => break,
            Some(Seen::Uplink(_)) => panic!("audio after turning off"),
            Some(Seen::Text(_)) => {}
        }
    }
    wait_for(&sat.dots, "off", |s| {
        s.link == Link::Off && s.phase == Phase::Idle
    })
    .await;
}

#[tokio::test]
async fn a_start_while_off_does_nothing() {
    let sat = satellite();
    assert!(sat.dots.start(pinna_dots::TriggerSource::WakeWord).is_ok());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(sat.dots.status().phase, Phase::Idle);
    assert_eq!(sat.dots.status().link, Link::Off);
}

#[test]
fn the_token_is_saved_with_mode_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dots = Dots::open(&dir.path().join("settings.toml"), 0.0);
    turn_on(&dots, 1, TOKEN);
    let meta = std::fs::metadata(dir.path().join("dots.toml")).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
}

/// Drains the Brain's inputs until `want` matches one, or fails after `WAIT`.
async fn expect_note(notes: &mut mpsc::Receiver<Input>, want: impl Fn(&Note) -> bool) -> Note {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, notes.recv()).await {
            Ok(Some(Input::Dots(n))) if want(&n) => return n,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => panic!("the Brain never heard the expected note"),
        }
    }
}

#[tokio::test]
async fn a_stop_reaches_the_task_even_when_its_queue_is_full() {
    let mut bridge = bridge().await;
    let mut sat = idle_satellite();
    turn_on(&sat.dots, bridge.port, TOKEN);
    // The task is behind: starts pile up until the queue refuses one.
    let mut queued = 0;
    while sat.dots.start(pinna_dots::TriggerSource::Button).is_ok() {
        queued += 1;
    }
    assert!(queued > 0);
    assert_eq!(
        sat.dots.start(pinna_dots::TriggerSource::Button),
        Err(super::StartError::QueueFull)
    );
    // The owner ends the call. The stop doesn't need room in the queue.
    sat.dots.stop();
    sat.notes = spawn_task(&sat.dots, Timing::default());

    let (mut seen, out) = tokio::time::timeout(WAIT, bridge.connections.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Hello { .. }
    ));
    welcome(&out).await;
    // Every queued start was asked for before the stop: none opens a call.
    expect_note(&mut sat.notes, |n| *n == Note::StartDropped).await;
    speak(&sat.dots);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(item)) = tokio::time::timeout_at(deadline, seen.recv()).await {
        assert!(
            !matches!(
                item,
                Seen::Text(ControlMessage::Trigger {
                    action: TriggerAction::Start,
                    ..
                }) | Seen::Uplink(_)
            ),
            "a cancelled start reached the bridge"
        );
    }
    assert_eq!(sat.dots.status().phase, Phase::Idle);
}

#[tokio::test]
async fn a_mute_reaches_the_task_even_when_its_queue_is_full() {
    let mut bridge = bridge().await;
    let mut sat = idle_satellite();
    turn_on(&sat.dots, bridge.port, TOKEN);
    while sat.dots.start(pinna_dots::TriggerSource::Button).is_ok() {}
    sat.dots.set_muted(true);
    sat.notes = spawn_task(&sat.dots, Timing::default());
    let (mut seen, out) = tokio::time::timeout(WAIT, bridge.connections.recv())
        .await
        .unwrap()
        .unwrap();
    // The bridge hears the mute in the hello, before any start could be sent.
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Hello { muted: true, .. }
    ));
    welcome(&out).await;
    speak(&sat.dots);
    no_uplink(&mut seen, Duration::from_millis(300)).await;
    assert_eq!(sat.dots.status().phase, Phase::Idle);
}

#[tokio::test]
async fn a_bridge_that_goes_silent_during_a_call_is_dropped_and_the_satellite_reconnects() {
    // The network drops without a close: no message, no pong, no error.
    let timing = Timing {
        send: Duration::from_millis(500),
        close: Duration::from_millis(200),
        ping_interval: Duration::from_millis(100),
        liveness: Duration::from_millis(400),
    };
    let mut bridge = bridge().await;
    let mut sat = satellite_with(timing);
    let (mut seen, out) = linked(&sat, &mut bridge).await;
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Trigger {
            action: TriggerAction::Start,
            ..
        }
    ));
    state(&out, "listening").await;
    wait_for(&sat.dots, "listening", |s| s.phase == Phase::Listening).await;
    speak(&sat.dots);
    next_uplink(&mut seen).await;

    // From here on the bridge says nothing (it still reads, as a half-open link does).
    let ended = expect_note(&mut sat.notes, |n| matches!(n, Note::Ended { .. })).await;
    assert_eq!(
        ended,
        Note::Ended {
            reason: "link_lost".into(),
            failed: true
        }
    );
    // The old connection gets no audio after the drop.
    loop {
        match tokio::time::timeout(WAIT, seen.recv()).await.unwrap() {
            Some(Seen::Closed) | None => break,
            Some(Seen::Uplink(_)) | Some(Seen::Text(_)) => {}
        }
    }
    speak(&sat.dots);
    // And the satellite comes back by itself.
    let (mut seen2, out2) = tokio::time::timeout(WAIT, bridge.connections.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        next_text(&mut seen2).await,
        ControlMessage::Hello { .. }
    ));
    welcome(&out2).await;
    wait_for(&sat.dots, "connected again", |s| s.link == Link::Connected).await;
    assert_eq!(sat.dots.status().phase, Phase::Idle);
    no_uplink(&mut seen2, Duration::from_millis(200)).await;
    drop(out);
}

#[tokio::test]
async fn an_incompatible_bridge_gets_no_call_and_the_owner_sees_why() {
    let mut bridge = bridge().await;
    let sat = satellite();
    turn_on(&sat.dots, bridge.port, TOKEN);
    let (mut seen, out) = tokio::time::timeout(WAIT, bridge.connections.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Hello { .. }
    ));
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    let w = r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle","audio_format":{"encoding":"pcm_s16le","sample_rate":48000,"channels":1,"frame_ms":20}}"#;
    out.send(Message::Text(w.into())).await.unwrap();
    wait_for(&sat.dots, "the incompatibility", |s| {
        s.last_error
            .as_ref()
            .is_some_and(|e| e.kind == ErrorKind::Incompatible)
    })
    .await;
    loop {
        match tokio::time::timeout(WAIT, seen.recv()).await.unwrap() {
            Some(Seen::Closed) | None => break,
            Some(Seen::Text(ControlMessage::Trigger {
                action: TriggerAction::Start,
                ..
            })) => {
                panic!("a start reached an incompatible bridge")
            }
            Some(Seen::Uplink(_)) => panic!("audio reached an incompatible bridge"),
            Some(Seen::Text(_)) => {}
        }
    }
    assert_ne!(sat.dots.status().link, Link::Connected);
}

#[tokio::test]
async fn a_start_older_than_its_time_to_live_opens_no_call() {
    let mut bridge = bridge().await;
    let mut sat = satellite();
    let (mut seen, out) = linked(&sat, &mut bridge).await;
    // A start that waited in the queue past its time to live, for example behind a
    // connection attempt: the Brain no longer holds the satellite for it.
    let stale = std::time::Instant::now()
        .checked_sub(super::START_REQUEST_TTL + Duration::from_millis(1))
        .unwrap();
    sat.dots
        .commands
        .try_send(super::Command::Start {
            source: pinna_dots::TriggerSource::WakeWord,
            after_stops: 0,
            requested_at: stale,
        })
        .unwrap();
    expect_note(&mut sat.notes, |n| *n == Note::StartDropped).await;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while let Ok(Some(item)) = tokio::time::timeout_at(deadline, seen.recv()).await {
        if let Seen::Text(ControlMessage::Trigger { .. }) = item {
            panic!("an expired start reached the bridge");
        }
    }
    assert_eq!(sat.dots.status().phase, Phase::Idle);
    // A start asked for now still opens a call.
    sat.dots.start(pinna_dots::TriggerSource::Button).unwrap();
    assert!(matches!(
        next_text(&mut seen).await,
        ControlMessage::Trigger {
            action: TriggerAction::Start,
            ..
        }
    ));
    drop(out);
}
