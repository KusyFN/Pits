//! The call's rules, driven through the public API as pinnad drives them (ADR 0050).

use std::time::{Duration, Instant};

use pinna_dots::protocol::{AudioFrame, AudioFrameKind, ControlMessage, FRAME_BYTES};
use pinna_dots::{
    EndReason, Event, FailureKind, Phase, Session, SessionConfig, Transmit, TriggerSource,
};

const WELCOME: &str = r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle"}"#;
const LISTENING: &str = r#"{"type":"state","state":"listening"}"#;
const SPEAKING: &str = r#"{"type":"state","state":"speaking"}"#;
const IDLE: &str = r#"{"type":"state","state":"idle","reason":"trigger_stop:button"}"#;

fn cfg() -> SessionConfig {
    SessionConfig {
        device_id: "test".into(),
        idle_timeout: Duration::from_secs(90),
        max_call: Duration::from_secs(600),
        start_timeout: Duration::from_secs(20),
        arm_window: Duration::from_secs(30),
        ping_interval: Duration::from_secs(20),
        liveness_timeout: Duration::from_secs(55),
    }
}

fn texts(s: &mut Session) -> Vec<ControlMessage> {
    let mut out = Vec::new();
    while let Some(t) = s.poll_transmit() {
        if let Transmit::Text(raw) = t {
            out.push(ControlMessage::from_json(&raw).unwrap());
        }
    }
    out
}

fn transmits(s: &mut Session) -> Vec<Transmit> {
    std::iter::from_fn(|| s.poll_transmit()).collect()
}

fn events(s: &mut Session) -> Vec<Event> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

fn loud_frame() -> Vec<u8> {
    std::iter::repeat_n(3000i16.to_le_bytes(), FRAME_BYTES / 2)
        .flatten()
        .collect()
}

fn downlink(pcm: &[u8]) -> Vec<u8> {
    AudioFrame {
        kind: AudioFrameKind::Downlink,
        seq: 1,
        pcm: pcm.to_vec(),
    }
    .encode()
}

/// A linked session, with the hello and welcome drained.
fn linked(t0: Instant) -> Session {
    let mut s = Session::new(cfg(), false, t0);
    s.on_connected(t0);
    s.on_text(WELCOME, t0);
    transmits(&mut s);
    events(&mut s);
    s
}

/// A linked session in a call the satellite started, with everything drained.
fn in_call(t0: Instant) -> Session {
    let mut s = linked(t0);
    s.start_call(TriggerSource::WakeWord, t0);
    s.on_text(LISTENING, t0);
    transmits(&mut s);
    events(&mut s);
    s
}

#[test]
fn connecting_says_hello_with_the_mute_state() {
    let t0 = Instant::now();
    let mut s = Session::new(cfg(), true, t0);
    s.on_connected(t0);
    match texts(&mut s).as_slice() {
        [ControlMessage::Hello { muted, .. }] => assert!(*muted),
        other => panic!("expected hello, got {other:?}"),
    }
}

#[test]
fn wake_word_start_opens_the_microphone_once_the_bridge_listens() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    assert!(s.start_call(TriggerSource::WakeWord, t0));
    assert!(matches!(
        texts(&mut s).as_slice(),
        [ControlMessage::Trigger { .. }]
    ));
    assert_eq!(events(&mut s), vec![Event::Phase(Phase::Connecting)]);
    assert!(!s.is_uplink_open(), "no audio before the call opens");

    s.on_text(LISTENING, t0);
    assert_eq!(
        events(&mut s),
        vec![Event::Phase(Phase::Listening), Event::Uplink(true)]
    );
    s.on_mic_frame(&loud_frame(), t0);
    match transmits(&mut s).as_slice() {
        [Transmit::Binary(b)] => {
            let f = AudioFrame::decode(b).unwrap();
            assert_eq!(f.kind, AudioFrameKind::Uplink);
            assert_eq!(f.pcm.len(), FRAME_BYTES);
        }
        other => panic!("expected one uplink frame, got {other:?}"),
    }
}

#[test]
fn microphone_frames_before_a_call_never_leave() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.on_mic_frame(&loud_frame(), t0);
    assert!(transmits(&mut s).is_empty());
}

#[test]
fn an_active_call_the_satellite_did_not_ask_for_keeps_the_microphone_closed() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.on_text(LISTENING, t0);
    assert!(!s.is_uplink_open());
    assert_eq!(s.phase(), Phase::Idle);
    s.on_mic_frame(&loud_frame(), t0);
    assert!(transmits(&mut s).is_empty());
    s.on_binary(&downlink(&loud_frame()), t0);
    assert!(events(&mut s).is_empty(), "no audio plays outside our call");
}

#[test]
fn an_expired_arm_window_does_not_open_the_microphone() {
    let t0 = Instant::now();
    let mut c = cfg();
    c.start_timeout = Duration::from_secs(120);
    let mut s = Session::new(c, false, t0);
    s.on_connected(t0);
    s.on_text(WELCOME, t0);
    s.start_call(TriggerSource::Button, t0);
    s.on_text(LISTENING, t0 + Duration::from_secs(31));
    assert!(!s.is_uplink_open());
}

#[test]
fn muting_closes_the_uplink_at_once_and_tells_the_bridge() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.set_muted(true);
    assert_eq!(events(&mut s), vec![Event::Uplink(false)]);
    assert!(matches!(
        texts(&mut s).as_slice(),
        [ControlMessage::Mute { muted: true }]
    ));
    s.on_mic_frame(&loud_frame(), t0);
    assert!(transmits(&mut s).is_empty());

    s.set_muted(false);
    assert_eq!(events(&mut s), vec![Event::Uplink(true)]);
}

#[test]
fn a_muted_satellite_does_not_start_a_call() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.set_muted(true);
    assert!(!s.start_call(TriggerSource::WakeWord, t0));
    assert_eq!(s.phase(), Phase::Idle);
}

#[test]
fn stopping_closes_the_uplink_drops_queued_audio_and_tells_the_bridge() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_mic_frame(&loud_frame(), t0);
    assert!(s.toggle(TriggerSource::Button, t0));
    let sent = transmits(&mut s);
    assert!(
        !sent.iter().any(|t| matches!(t, Transmit::Binary(_))),
        "the frame queued before the stop must not go out: {sent:?}"
    );
    assert!(
        sent.iter()
            .any(|t| matches!(t, Transmit::Text(raw) if raw.contains(r#""action":"stop""#)))
    );
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Uplink(false)));
    assert!(ev.contains(&Event::FlushPlayback));
    assert!(ev.contains(&Event::Ended(EndReason::Local)));
    s.on_mic_frame(&loud_frame(), t0);
    assert!(transmits(&mut s).is_empty());
}

#[test]
fn the_bridge_ending_the_call_ends_it_here() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_text(IDLE, t0);
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Uplink(false)));
    assert!(ev.contains(&Event::Ended(EndReason::Bridge(Some(
        "trigger_stop:button".into()
    )))));
    assert_eq!(s.phase(), Phase::Idle);
}

#[test]
fn speaking_and_downlink_audio_play_during_the_call() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_text(SPEAKING, t0);
    s.on_binary(&downlink(&loud_frame()), t0);
    let ev = events(&mut s);
    assert_eq!(ev[0], Event::Phase(Phase::Speaking));
    assert!(matches!(&ev[1], Event::Downlink(p) if p.len() == FRAME_BYTES));
    assert!(
        s.is_uplink_open(),
        "full duplex: the owner can talk over the Dot"
    );
}

#[test]
fn losing_the_link_during_a_call_ends_it_with_a_failure() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_disconnected(t0);
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Uplink(false)));
    assert!(ev.contains(&Event::Ended(EndReason::LinkLost)));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Failed(f) if f.kind == FailureKind::Unreachable))
    );
    s.on_mic_frame(&loud_frame(), t0);
    assert!(transmits(&mut s).is_empty());
}

#[test]
fn a_silent_call_ends_after_the_idle_timeout() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_tick(t0 + Duration::from_secs(89));
    assert_eq!(s.phase(), Phase::Listening);
    s.on_tick(t0 + Duration::from_secs(90));
    assert!(events(&mut s).contains(&Event::Ended(EndReason::IdleTimeout)));
}

#[test]
fn speech_keeps_the_call_open() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.on_mic_frame(&loud_frame(), t0 + Duration::from_secs(60));
    s.on_tick(t0 + Duration::from_secs(120));
    assert_eq!(s.phase(), Phase::Listening);
}

#[test]
fn a_call_ends_at_the_maximum_duration_even_with_speech() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    let end = t0 + Duration::from_secs(600);
    s.on_binary(&downlink(&loud_frame()), end - Duration::from_secs(1));
    s.on_tick(end);
    assert!(events(&mut s).contains(&Event::Ended(EndReason::MaxDuration)));
}

#[test]
fn a_start_the_bridge_never_opens_times_out() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.start_call(TriggerSource::WakeWord, t0);
    transmits(&mut s);
    s.on_tick(t0 + Duration::from_secs(20));
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Ended(EndReason::StartTimeout)));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Failed(f) if f.code == "start_timeout"))
    );
    assert!(texts(&mut s).iter().any(|m| matches!(
        m,
        ControlMessage::Trigger {
            action: pinna_dots::protocol::TriggerAction::Stop,
            ..
        }
    )));
}

#[test]
fn a_start_while_disconnected_waits_for_the_link() {
    let t0 = Instant::now();
    let mut s = Session::new(cfg(), false, t0);
    assert!(s.start_call(TriggerSource::Button, t0));
    assert!(events(&mut s).contains(&Event::ConnectNow));
    assert!(transmits(&mut s).is_empty());

    let t1 = t0 + Duration::from_secs(2);
    s.on_connected(t1);
    s.on_text(WELCOME, t1);
    let sent = texts(&mut s);
    assert!(matches!(sent[0], ControlMessage::Hello { .. }));
    assert!(matches!(sent[1], ControlMessage::Trigger { .. }));
    s.on_text(LISTENING, t1);
    assert!(s.is_uplink_open());
}

#[test]
fn a_start_while_disconnected_fails_if_the_bridge_stays_away() {
    let t0 = Instant::now();
    let mut s = Session::new(cfg(), false, t0);
    s.start_call(TriggerSource::Button, t0);
    events(&mut s);
    s.on_tick(t0 + Duration::from_secs(20));
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Phase(Phase::Idle)));
    assert!(ev.iter().any(
        |e| matches!(e, Event::Failed(f) if f.kind == FailureKind::Unreachable && f.code == "bridge_unreachable")
    ));
}

#[test]
fn an_expired_chatgpt_sign_in_asks_for_a_new_login() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.start_call(TriggerSource::WakeWord, t0);
    events(&mut s);
    s.on_text(
        r#"{"type":"error","code":"auth_required","message":"ChatGPT session expired; run `dotdot login`"}"#,
        t0,
    );
    s.on_text(
        r#"{"type":"state","state":"idle","reason":"start_failed"}"#,
        t0,
    );
    let ev = events(&mut s);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Failed(f) if f.kind == FailureKind::LoginNeeded))
    );
    assert_eq!(s.phase(), Phase::Idle);
}

#[test]
fn a_silent_bridge_is_dropped_and_pinged_before_that() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.on_tick(t0 + Duration::from_secs(20));
    assert!(matches!(
        texts(&mut s).as_slice(),
        [ControlMessage::Ping { .. }]
    ));
    s.on_tick(t0 + Duration::from_secs(55));
    assert!(events(&mut s).contains(&Event::DropLink));
}

#[test]
fn the_bridge_pings_and_gets_its_pong() {
    let t0 = Instant::now();
    let mut s = linked(t0);
    s.on_text(r#"{"type":"ping","ts":1.5}"#, t0);
    assert_eq!(texts(&mut s), vec![ControlMessage::Pong { ts: 1.5 }]);
}

#[test]
fn next_wakeup_covers_the_call_limits() {
    let t0 = Instant::now();
    let s = in_call(t0);
    let at = s.next_wakeup().unwrap();
    assert!(at <= t0 + Duration::from_secs(20), "the ping comes first");
}

#[test]
fn shutdown_ends_the_call_and_tells_the_bridge() {
    let t0 = Instant::now();
    let mut s = in_call(t0);
    s.shutdown();
    assert!(events(&mut s).contains(&Event::Ended(EndReason::Shutdown)));
    assert!(!texts(&mut s).is_empty());
}

/// A start that waits for the link, then a `welcome` from a bridge this satellite can't
/// talk to: no trigger, no call, a failure the owner can act on, and the link dropped.
fn refused_welcome(welcome: &str) -> (Vec<ControlMessage>, Vec<Event>, Session) {
    let t0 = Instant::now();
    let mut s = Session::new(cfg(), false, t0);
    assert!(s.start_call(TriggerSource::WakeWord, t0));
    s.on_connected(t0);
    s.on_text(welcome, t0);
    let sent = texts(&mut s);
    let seen = events(&mut s);
    (sent, seen, s)
}

fn assert_refused(sent: &[ControlMessage], seen: &[Event], s: &Session) {
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ControlMessage::Trigger { .. })),
        "no trigger may reach an incompatible bridge: {sent:?}"
    );
    assert!(seen.iter().any(
        |e| matches!(e, Event::Failed(f) if f.kind == FailureKind::Incompatible && f.code == "incompatible")
    ));
    assert!(seen.contains(&Event::DropLink));
    assert!(seen.contains(&Event::Ended(EndReason::LinkLost)));
    assert_eq!(s.phase(), Phase::Idle);
    assert!(!s.is_uplink_open());
}

#[test]
fn a_bridge_with_another_protocol_version_gets_no_call() {
    let (sent, seen, s) = refused_welcome(
        r#"{"type":"welcome","protocol_version":2,"backend":"chatgpt-dot-call","session_state":"idle"}"#,
    );
    assert_refused(&sent, &seen, &s);
}

#[test]
fn a_bridge_with_another_sample_rate_gets_no_call() {
    let (sent, seen, s) = refused_welcome(
        r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle","audio_format":{"encoding":"pcm_s16le","sample_rate":24000,"channels":1,"frame_ms":20}}"#,
    );
    assert_refused(&sent, &seen, &s);
    let Some(Event::Failed(f)) = seen.iter().find(|e| matches!(e, Event::Failed(_))) else {
        unreachable!()
    };
    assert!(f.message.contains("24000"), "{}", f.message);
    assert!(f.message.contains("sample_rate = 16000"), "{}", f.message);
}

#[test]
fn a_bridge_with_another_encoding_or_frame_length_gets_no_call() {
    for format in [
        r#"{"encoding":"pcm_f32le","sample_rate":16000,"channels":1,"frame_ms":20}"#,
        r#"{"encoding":"pcm_s16le","sample_rate":16000,"channels":2,"frame_ms":20}"#,
        r#"{"encoding":"pcm_s16le","sample_rate":16000,"channels":1,"frame_ms":10}"#,
    ] {
        let welcome = format!(
            r#"{{"type":"welcome","protocol_version":1,"backend":"x","session_state":"idle","audio_format":{format}}}"#
        );
        let (sent, seen, s) = refused_welcome(&welcome);
        assert_refused(&sent, &seen, &s);
    }
}

#[test]
fn a_welcome_with_the_expected_format_or_none_starts_the_waiting_call() {
    for welcome in [
        WELCOME.to_string(),
        r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle","audio_format":{"encoding":"pcm_s16le","sample_rate":16000,"channels":1,"frame_ms":20}}"#.to_string(),
    ] {
        let (sent, seen, _) = refused_welcome(&welcome);
        assert!(sent.iter().any(|m| matches!(
            m,
            ControlMessage::Trigger {
                action: pinna_dots::protocol::TriggerAction::Start,
                ..
            }
        )));
        assert!(!seen.contains(&Event::DropLink));
    }
}
