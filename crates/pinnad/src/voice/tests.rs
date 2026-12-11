//! Home Assistant event sequences before standalone mode (ADR 0017).

use super::*;

struct Device {
    brain: Brain,
    events: mpsc::Receiver<DeviceEvent>,
    _dir: tempfile::TempDir,
}

impl Device {
    fn new() -> Self {
        Self::with_claims(None)
    }

    /// A device in a group whose claims are `sink`'s.
    fn with_claims(sink: Option<Arc<FakeClaims>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (esp, events) = EsphomeHandle::detached(64);
        let brain = Brain::new(
            esp,
            None,
            Arc::default(),
            watch::channel(LedState::default()).0,
            watch::channel(Snapshot::default()).0,
            mpsc::channel(64).0,
            Options {
                reminders: None,
                key_file: dir.path().join("key"),
                settings_file: dir.path().join("settings.toml"),
                wake_words: crate::wakewords::test_catalogue(),
                active_wake_words: vec!["alexa_v0.1".into()],
                keywords: None,
                defaults: Defaults {
                    node_name: "pinna-test".into(),
                    friendly_name: "Test".into(),
                    default_name: true,
                    wake_sound: false,
                    update_channel: crate::updates::UpdateChannel::Off,
                },
                updates: None,
                mdns: None,
                encrypted: false,
                has_hw_privacy: false,
                privacy_trigger: Vec::new(),
                mute_lamp: None,
                airplay: false,
                bluetooth: false,
                sendspin: None,
                settings: Settings::default(),
            },
        );
        let brain = match sink {
            Some(sink) => brain.with_arbitration(sink),
            None => brain,
        };
        Self {
            brain,
            events,
            _dir: dir,
        }
    }

    #[track_caller]
    fn expect(&mut self, expected: &[DeviceEvent]) {
        let mut actual = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            actual.push(event);
        }
        assert_eq!(actual, expected);
    }

    async fn ha(&mut self, cmd: HaCommand) {
        self.brain.handle(Input::Ha(cmd)).await;
    }

    async fn voice(&mut self, event: VoiceEventType, data: &[(&str, &str)]) {
        self.ha(HaCommand::VoiceEvent {
            event,
            data: data.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        })
        .await;
    }

    async fn wake(&mut self) {
        self.brain
            .handle(Input::Wake {
                id: "alexa_v0.1".into(),
                score: 0.9,
                level: -30.0,
            })
            .await;
    }

    async fn listen(&mut self) {
        self.ha(HaCommand::VoiceSubscribed(true)).await;
        self.wake().await;
        assert!(matches!(self.brain.phase, Phase::Starting(_)));
        assert!(!self.brain.conversation_id.is_empty());
        self.expect(&[
            last_wake(),
            voice_event("wake_word"),
            last_speaker(""),
            start(&self.brain.conversation_id, Some("Alexa")),
        ]);
        self.ha(HaCommand::VoiceStarted {
            port: 0,
            error: false,
        })
        .await;
        self.expect(&[voice_event("listening")]);
        assert!(matches!(self.brain.phase, Phase::Listening(_)));
        assert!(self.brain.shared.streaming.load(Ordering::SeqCst));
    }

    async fn reply(&mut self) -> u64 {
        self.voice(VoiceEventType::SttVadEnd, &[]).await;
        assert!(matches!(self.brain.phase, Phase::Thinking(_)));
        assert!(!self.brain.shared.streaming.load(Ordering::SeqCst));
        self.expect(&[voice_event("thinking")]);
        self.voice(VoiceEventType::TtsEnd, &[("url", "http://ha.test/reply")])
            .await;
        let token = self.brain.playback.as_ref().unwrap().0;
        self.brain.handle(Input::PlaybackStarted { token }).await;
        assert_eq!(self.brain.phase, Phase::Speaking);
        self.expect(&[voice_event("replying")]);
        token
    }
}

fn event(entity: &str, kind: &str) -> DeviceEvent {
    DeviceEvent::Event {
        object_id: entity.into(),
        event_type: kind.into(),
    }
}
fn voice_event(kind: &str) -> DeviceEvent {
    event("voice_assistant", kind)
}
fn last_wake() -> DeviceEvent {
    DeviceEvent::TextSensorState {
        object_id: "last_wake_word".into(),
        value: "Alexa".into(),
    }
}
fn last_speaker(value: &str) -> DeviceEvent {
    DeviceEvent::TextSensorState {
        object_id: "last_speaker".into(),
        value: value.into(),
    }
}
fn start(id: &str, phrase: Option<&str>) -> DeviceEvent {
    DeviceEvent::VoiceStart {
        conversation_id: id.into(),
        wake_word_phrase: phrase.map(str::to_owned),
        use_vad: true,
        wake_word_audio: None,
    }
}

#[tokio::test]
async fn last_speaker_is_empty_at_each_request_and_follows_recognition() {
    let mut d = Device::new();
    // The wake word's request cleared it (`listen` expects the event).
    d.listen().await;
    let epoch = d.brain.shared.speaker.epoch();
    let said = |value: &str, epoch| Input::LastSpeaker {
        epoch,
        value: value.into(),
    };

    d.brain.handle(said("Anna", epoch)).await;
    d.expect(&[last_speaker("Anna")]);
    // An answer for an older request is dropped.
    d.brain.handle(said("Ben", epoch - 1)).await;
    d.expect(&[]);

    // Action starts the next request, which empties it again.
    let token = d.reply().await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.expect(&[
        DeviceEvent::AnnounceFinished { success: true },
        voice_event("finished"),
    ]);
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    d.expect(&[
        event("action", "press"),
        last_speaker(""),
        start(&d.brain.conversation_id, None),
    ]);
    let next = d.brain.shared.speaker.epoch();
    assert_ne!(next, epoch);

    // Nobody was confident: the session ends as Everyone else.
    d.brain.handle(said("Everyone else", next)).await;
    d.expect(&[last_speaker("Everyone else")]);
}

#[tokio::test]
async fn wake_without_subscription_never_starts() {
    let mut d = Device::new();
    d.wake().await;
    d.expect(&[last_wake(), voice_event("wake_word")]);
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn run_waits_for_reply_completion() {
    let mut d = Device::new();
    d.listen().await;
    let token = d.reply().await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    assert_eq!(d.brain.phase, Phase::Speaking);
    d.expect(&[]);
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.expect(&[
        DeviceEvent::AnnounceFinished { success: true },
        voice_event("finished"),
    ]);
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn continuing_run_uses_the_conversation_id_from_home_assistant() {
    let mut d = Device::new();
    d.listen().await;
    d.voice(
        VoiceEventType::IntentEnd,
        &[
            ("continue_conversation", "1"),
            ("conversation_id", "conversation"),
        ],
    )
    .await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.expect(&[
        voice_event("finished"),
        last_speaker(""),
        start("conversation", None),
    ]);
}

#[tokio::test]
async fn a_continued_run_keeps_the_wake_words_level_and_a_button_run_has_none() {
    let mut d = Device::new();
    d.listen().await;
    assert_eq!(d.brain.shared.mic.talker_level(), Some(-30.0));
    d.voice(
        VoiceEventType::IntentEnd,
        &[
            ("continue_conversation", "1"),
            ("conversation_id", "conversation"),
        ],
    )
    .await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.expect(&[
        voice_event("finished"),
        last_speaker(""),
        start("conversation", None),
    ]);
    assert_eq!(d.brain.shared.mic.talker_level(), Some(-30.0));

    // The continued run ends; the Action button starts a run of its own.
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    assert!(matches!(d.brain.phase, Phase::Starting(_)));
    assert_eq!(d.brain.shared.mic.talker_level(), None);
}

/// The satellite group's claims for a test: what was sent, and whether the
/// group arbitrates and has another claimer.
struct FakeClaims {
    on: bool,
    claimers: bool,
    sent: std::sync::Mutex<Vec<crate::group::claim::Claim>>,
}

impl FakeClaims {
    fn new(on: bool, claimers: bool) -> Arc<Self> {
        Arc::new(Self {
            on,
            claimers,
            sent: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn sent(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

impl crate::group::claims::Sink for FakeClaims {
    fn window(&self) -> std::time::Duration {
        crate::group::claim::WINDOW
    }

    fn on(&self) -> bool {
        self.on
    }

    fn claimers(&self) -> bool {
        self.claimers
    }

    fn claim(
        &self,
        word: &str,
        level: f32,
        score: f32,
        busy: bool,
    ) -> Option<crate::group::claim::Claim> {
        Some(crate::group::claim::Claim {
            group_id: "00112233445566778899aabbccddeeff".into(),
            mac: "aa:bb:cc:dd:ee:01".into(),
            word: word.into(),
            level,
            score,
            busy,
            start: [0; 8],
            counter: 0,
        })
    }

    fn send(&self, claim: crate::group::claim::Claim) {
        self.sent.lock().unwrap().push(claim);
    }

    fn name(&self, _mac: &str) -> String {
        "Kitchen".into()
    }
}

/// A claim from another member for the wake word, louder or quieter.
fn heard(word: &str, level: f32) -> crate::group::claim::Claim {
    crate::group::claim::Claim {
        group_id: "00112233445566778899aabbccddeeff".into(),
        mac: "aa:bb:cc:dd:ee:09".into(),
        word: word.into(),
        level,
        score: 0.9,
        busy: false,
        start: [1; 8],
        counter: 1,
    }
}

#[tokio::test]
async fn a_wake_word_stands_down_for_a_louder_claim_with_no_sound_or_request() {
    let claims = FakeClaims::new(true, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    // Held for the window: nothing starts, nothing is sent to Home Assistant.
    d.expect(&[]);
    assert_eq!(claims.sent(), 1);
    assert_eq!(d.brain.phase, Phase::Idle);

    d.brain
        .handle(Input::Claim(heard("alexa_v0.1", -20.0)))
        .await;
    d.expect(&[]);
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(d.brain.pending.is_none());
    assert_eq!(d.brain.answered_by, "Kitchen");
    assert_eq!(claims.sent(), 1);
}

#[tokio::test]
async fn a_wake_word_wins_after_the_window_and_starts_the_run() {
    let claims = FakeClaims::new(true, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    d.expect(&[]);
    let token = d.brain.pending.as_ref().unwrap().token;

    // A quieter claim, and one for another word, leave the answer here.
    d.brain
        .handle(Input::Claim(heard("alexa_v0.1", -40.0)))
        .await;
    d.brain.handle(Input::Claim(heard("hey_x", -10.0))).await;
    d.expect(&[]);

    d.brain.handle(Input::Arbitrate { token }).await;
    d.expect(&[
        last_wake(),
        voice_event("wake_word"),
        last_speaker(""),
        start(&d.brain.conversation_id, Some("Alexa")),
    ]);
    assert!(d.brain.answered_by.is_empty());
}

#[tokio::test]
async fn a_wake_word_muted_during_its_window_starts_nothing() {
    let claims = FakeClaims::new(true, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    d.expect(&[]);
    let token = d.brain.pending.as_ref().unwrap().token;

    d.brain.sw_muted = true;
    d.brain.handle(Input::Arbitrate { token }).await;
    // No run, and no refusal said for a mute the owner chose.
    d.expect(&[]);
    assert!(d.brain.pending.is_none());
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn a_calibrating_member_claims_without_the_busy_bonus() {
    let claims = FakeClaims::new(true, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.brain.calibration = Some(crate::calibration::Calibration::start(
        d.brain.settings.wake_sensitivity,
        Instant::now(),
    ));
    d.wake().await;
    let sent = claims.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].busy);
    // The calibration counts the wake itself: nothing waits.
    assert!(d.brain.pending.is_none());
}

#[tokio::test]
async fn a_playing_message_makes_the_claim_busy() {
    let claims = FakeClaims::new(true, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    // A message from the group plays while the phase stays Idle.
    d.brain.playback = Some((7, PlaybackKind::Message, tokio::spawn(async {})));
    d.wake().await;
    let sent = claims.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].busy);
    assert!(d.brain.pending.as_ref().unwrap().busy);
}

#[tokio::test]
async fn a_member_with_no_other_claimer_answers_at_once() {
    let claims = FakeClaims::new(true, false);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    assert!(d.brain.pending.is_none());
    assert_eq!(claims.sent(), 0);
    d.expect(&[
        last_wake(),
        voice_event("wake_word"),
        last_speaker(""),
        start(&d.brain.conversation_id, Some("Alexa")),
    ]);
}

#[tokio::test]
async fn switched_off_sends_no_claims_and_ignores_others() {
    let claims = FakeClaims::new(false, true);
    let mut d = Device::with_claims(Some(claims.clone()));
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.brain.handle(Input::Claim(heard("alexa_v0.1", 0.0))).await;
    d.wake().await;
    assert_eq!(claims.sent(), 0);
    assert!(d.brain.pending.is_none());
    assert!(d.brain.answered_by.is_empty());
    d.expect(&[
        last_wake(),
        voice_event("wake_word"),
        last_speaker(""),
        start(&d.brain.conversation_id, Some("Alexa")),
    ]);
}

#[tokio::test]
async fn wake_interrupts_the_reply_before_starting_again() {
    let mut d = Device::new();
    d.listen().await;
    d.reply().await;
    d.wake().await;
    d.expect(&[
        DeviceEvent::AnnounceFinished { success: true },
        voice_event("stopped"),
        DeviceEvent::VoiceStop,
        last_wake(),
        voice_event("wake_word"),
        last_speaker(""),
        start(&d.brain.conversation_id, Some("Alexa")),
    ]);
}

#[tokio::test]
async fn stop_discards_late_events_through_run_end() {
    let mut d = Device::new();
    d.listen().await;
    let (tx, rx) = oneshot::channel();
    d.brain
        .handle(Input::Api(ApiCommand::StopConversation(tx)))
        .await;
    rx.await.unwrap().unwrap();
    d.expect(&[voice_event("stopped"), DeviceEvent::VoiceStop]);
    d.voice(VoiceEventType::TtsEnd, &[("url", "http://ha.test/stale")])
        .await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.expect(&[]);
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(d.brain.playback.is_none());
    assert!(!d.brain.shared.streaming.load(Ordering::SeqCst));
    assert!(!d.brain.stale_run);
}

#[tokio::test]
async fn last_client_disconnect_stops_without_sending_voice_stop() {
    let mut d = Device::new();
    d.brain.clients = 1;
    d.listen().await;
    d.ha(HaCommand::ClientDisconnected).await;
    d.expect(&[voice_event("stopped")]);
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn timer_finish_interrupts_and_action_dismisses() {
    let mut d = Device::new();
    d.listen().await;
    let timer = |event| HaCommand::Timer {
        event,
        id: "tea".into(),
        name: "Tea".into(),
        total_seconds: 10,
        seconds_left: 10,
        is_active: true,
    };
    d.ha(timer(TimerEventType::Started)).await;
    d.expect(&[event("timer", "started")]);
    assert_eq!(d.brain.snapshot().timers[0].id, "tea");
    d.ha(timer(TimerEventType::Finished)).await;
    d.expect(&[
        event("timer", "finished"),
        voice_event("stopped"),
        DeviceEvent::VoiceStop,
    ]);
    assert!(d.brain.snapshot().timers.is_empty());
    assert!(d.brain.snapshot().alarm_ringing);
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    d.expect(&[event("action", "press")]);
    assert!(!d.brain.snapshot().alarm_ringing);
    assert!(d.brain.playback.is_none());
}

#[tokio::test]
async fn a_confirmation_takes_the_action_press_for_itself() {
    let mut d = Device::new();
    d.listen().await;
    d.ha(HaCommand::Timer {
        event: TimerEventType::Finished,
        id: "tea".into(),
        name: "Tea".into(),
        total_seconds: 10,
        seconds_left: 0,
        is_active: true,
    })
    .await;
    while d.events.try_recv().is_ok() {}
    assert!(d.brain.snapshot().alarm_ringing);
    d.brain.sw_muted = true;
    d.brain.boot_done = true;

    let (pressed, press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() + Duration::from_secs(60),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    d.brain.refresh();
    // The ring shows it, above the muted ring.
    assert_eq!(d.brain.leds.borrow().base, Effect::Confirm);

    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    press.await.expect("the press reached the confirmation");
    // Held on past the long-press time and let go: still the confirmation's.
    d.brain
        .handle(Input::Button(ButtonEvent::LongPress(Button::Action)))
        .await;
    d.brain
        .handle(Input::Button(ButtonEvent::Release(Button::Action)))
        .await;
    // It stopped no alarm and told Home Assistant nothing.
    assert!(d.brain.snapshot().alarm_ringing);
    d.expect(&[]);
    d.brain.refresh();
    assert_ne!(d.brain.leds.borrow().base, Effect::Confirm);

    // The next press is the satellite's again.
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    d.expect(&[event("action", "press")]);
}

/// A device in standalone mode, in a group: where holding Action turns the
/// baby monitor on and off (ADR 0046). Keep the sender: the group is live.
fn in_a_group(d: &mut Device) -> watch::Sender<Arc<crate::standalone::AssistLive>> {
    use crate::group::{Joined, Persisted, seal::Key};
    use crate::standalone::AssistLive;
    let group = Persisted {
        on: true,
        joined: Some(Joined {
            id: "00112233445566778899aabbccddeeff".into(),
            key: Key::new([9; 32]),
            members: Vec::new(),
        }),
        ..Persisted::default()
    };
    let (live, live_rx) = watch::channel(Arc::new(AssistLive {
        group,
        ..AssistLive::empty()
    }));
    d.brain.local = local::Local::new(live_rx, Arc::new(local::NoopSpawner));
    d.brain.settings.mode = Mode::Standalone;
    live
}

/// The overlay the ring shows now, if any.
fn overlay(d: &Device) -> Option<Effect> {
    d.brain.leds.borrow().overlay.map(|(effect, _)| effect)
}

#[tokio::test]
async fn a_hold_of_action_turns_the_baby_monitor_on_and_off_without_a_request() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let monitor = d.brain.shared.baby_monitor.clone();
    for on in [true, false] {
        d.brain
            .handle(Input::Button(ButtonEvent::Press(Button::Action)))
            .await;
        // Nothing started: no request, and no refusal of one.
        assert_eq!(d.brain.phase, Phase::Idle);
        assert_eq!(overlay(&d), None);
        d.brain
            .handle(Input::Button(ButtonEvent::LongPress(Button::Action)))
            .await;
        assert_eq!(monitor.is_on(), on);
        d.brain
            .handle(Input::Button(ButtonEvent::Release(Button::Action)))
            .await;
        assert_eq!(monitor.is_on(), on);
        assert_eq!(d.brain.phase, Phase::Idle);
        assert_eq!(overlay(&d), None);
        // Home Assistant still hears both.
        d.expect(&[event("action", "press"), event("action", "long_press")]);
        // Far enough apart not to count as a double press.
        d.brain.last_press.clear();
    }
}

/// Muted with the baby monitor on, a hold of Action still turns it off at the
/// room and plays the off tone; no error shows (ADR 0046).
#[tokio::test]
async fn a_hold_of_action_turns_the_baby_monitor_off_while_muted() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let monitor = d.brain.shared.baby_monitor.clone();
    monitor.turn_on();
    d.brain.sw_muted = true;
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    d.brain
        .handle(Input::Button(ButtonEvent::LongPress(Button::Action)))
        .await;
    assert!(!monitor.is_on());
    assert!(matches!(&d.brain.playback, Some((_, PlaybackKind::Cue, _))));
    d.brain
        .handle(Input::Button(ButtonEvent::Release(Button::Action)))
        .await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert_eq!(overlay(&d), None);
}

/// Muted with the baby monitor on, a tap of Action gives the muted error and
/// starts no run (ADR 0046).
#[tokio::test]
async fn a_tap_of_action_while_muted_gives_the_error_and_starts_nothing() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let monitor = d.brain.shared.baby_monitor.clone();
    monitor.turn_on();
    d.brain.sw_muted = true;
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    d.brain
        .handle(Input::Button(ButtonEvent::Release(Button::Action)))
        .await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(d.brain.local.run.is_none());
    assert_eq!(overlay(&d), Some(Effect::Error));
    assert!(monitor.is_on());
}

/// The alarm sounds beside a reply: the reply keeps its playback and its
/// phase, and its own end still ends it (ADR 0046).
#[tokio::test]
async fn an_alarm_during_a_reply_leaves_the_reply_as_it_was() {
    let mut d = Device::new();
    let token = 7;
    let task = tokio::spawn(std::future::pending::<()>());
    d.brain.playback = Some((token, PlaybackKind::Tts, task));
    d.brain.phase = Phase::Speaking;
    d.brain
        .handle(Input::Monitor(crate::monitor::play::Note::Alarm))
        .await;
    assert_eq!(d.brain.phase, Phase::Speaking);
    assert!(matches!(&d.brain.playback, Some((t, PlaybackKind::Tts, _)) if *t == token));
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    assert!(d.brain.playback.is_none());
}

/// An idle satellite sounds the alarm on its speaker and keeps no playback
/// of its own for it (ADR 0046).
#[tokio::test]
async fn an_idle_satellite_sounds_the_alarm_on_its_speaker() {
    let mut d = Device::new();
    let dir = tempfile::tempdir().unwrap();
    let speaker = Arc::new(Speaker::new(pinna_audio::SpeakerConfig::new(
        pinna_audio::Backend::WavFile(dir.path().join("out.wav")),
    )));
    d.brain.speaker = Some(speaker.clone());
    let mut state = speaker.state();
    d.brain
        .handle(Input::Monitor(crate::monitor::play::Note::Alarm))
        .await;
    tokio::time::timeout(
        Duration::from_secs(2),
        state.wait_for(|s| *s != pinna_audio::PlaybackState::Idle),
    )
    .await
    .expect("the alarm sounds")
    .unwrap();
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(d.brain.playback.is_none());
}

#[tokio::test]
async fn in_a_group_a_tap_of_action_starts_its_request_at_the_release() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    assert_eq!(overlay(&d), None);
    d.brain
        .handle(Input::Button(ButtonEvent::Release(Button::Action)))
        .await;
    // The request was started: with no assistant set up, it is refused.
    assert_eq!(overlay(&d), Some(Effect::Error));
    assert!(!d.brain.shared.baby_monitor.is_on());
}

/// Press, hold for 2 s, release.
async fn hold(d: &mut Device) {
    action(d, ButtonEvent::Press).await;
    action(d, ButtonEvent::LongPress).await;
    action(d, ButtonEvent::Release).await;
    // Far enough apart not to count as a double press.
    d.brain.last_press.clear();
}

/// Another Hold action replaces the baby monitor in a group, but while the
/// monitor is on, a hold still turns it off and does nothing else (ADR 0046).
#[tokio::test]
async fn another_hold_action_runs_instead_and_a_hold_still_turns_the_monitor_off() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let monitor = d.brain.shared.baby_monitor.clone();
    d.brain
        .settings
        .set_gesture(Gesture::Hold, ButtonAction::Mute, None);
    hold(&mut d).await;
    assert!(d.brain.sw_muted);
    assert!(!monitor.is_on());
    hold(&mut d).await;
    assert!(!d.brain.sw_muted);
    monitor.turn_on();
    hold(&mut d).await;
    assert!(!monitor.is_on());
    assert!(!d.brain.sw_muted);
}

/// Turned on before a switch to Home Assistant mode, the baby monitor still
/// turns off with a hold, and the press starts no request (ADR 0046).
#[tokio::test]
async fn a_hold_turns_the_baby_monitor_off_in_home_assistant_mode() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::Nothing);
    let monitor = d.brain.shared.baby_monitor.clone();
    monitor.turn_on();
    hold(&mut d).await;
    assert!(!monitor.is_on());
    assert_eq!(d.brain.phase, Phase::Idle);
    d.expect(&[event("action", "press"), event("action", "long_press")]);
}

/// Chosen outside a group, the Baby monitor hold refuses: the ring flashes
/// red and the monitor stays off (ADR 0046).
#[tokio::test]
async fn the_baby_monitor_hold_outside_a_group_flashes_red() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::BabyMonitor);
    d.brain.settings.mode = Mode::Standalone;
    hold(&mut d).await;
    assert!(!d.brain.shared.baby_monitor.is_on());
    assert!(flashed_red(&d));
}

/// With the microphones off, a hold doesn't turn the baby monitor on
/// (ADR 0046).
#[tokio::test]
async fn a_hold_while_muted_doesnt_turn_the_baby_monitor_on() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    d.brain.sw_muted = true;
    hold(&mut d).await;
    assert!(!d.brain.shared.baby_monitor.is_on());
    assert!(flashed_red(&d));
}

/// Home Assistant's Action hold shows the default in a group and offers Baby
/// monitor; a press can't take it (ADR 0046).
#[tokio::test]
async fn home_assistant_offers_the_baby_monitor_for_the_hold_only() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let select = |object_id: &str, state: &str| HaCommand::Select {
        object_id: object_id.into(),
        state: state.into(),
    };
    let state = |object_id: &str, state: &str| DeviceEvent::SelectState {
        object_id: object_id.into(),
        state: state.into(),
    };
    d.ha(select("action_press", "Baby monitor")).await;
    d.expect(&[state("action_press", "Start a request")]);
    d.ha(select("action_hold", "Nothing")).await;
    d.expect(&[state("action_hold", "Nothing")]);
    d.ha(select("action_hold", "Baby monitor")).await;
    d.expect(&[state("action_hold", "Baby monitor")]);
    assert_eq!(
        d.brain.gesture_action(Gesture::Hold),
        ButtonAction::BabyMonitor
    );
}

#[tokio::test]
async fn in_home_assistant_mode_a_hold_of_action_only_tells_home_assistant() {
    let mut d = Device::new();
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    while d.events.try_recv().is_ok() {}
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    // The request starts at the press, as before.
    assert!(matches!(d.brain.phase, Phase::Starting(_)));
    d.brain
        .handle(Input::Button(ButtonEvent::LongPress(Button::Action)))
        .await;
    assert!(!d.brain.shared.baby_monitor.is_on());
}

#[tokio::test]
async fn a_baby_monitor_on_keeps_an_update_from_restarting_the_satellite() {
    let d = Device::new();
    assert!(!d.brain.baby_monitor_busy());
    d.brain.shared.baby_monitor.turn_on();
    assert!(d.brain.baby_monitor_busy());
    assert!(d.brain.snapshot().baby_monitor.on_since.is_some());
}

#[tokio::test]
async fn home_assistant_turns_the_baby_monitor_off_and_sets_its_sensitivity() {
    use crate::monitor::noise::Sensitivity;
    let mut d = Device::new();
    let monitor = d.brain.shared.baby_monitor.clone();
    monitor.turn_on();
    d.ha(HaCommand::Button {
        object_id: "turn_off_baby_monitor".into(),
    })
    .await;
    assert!(!monitor.is_on());

    let select = |state: &str| DeviceEvent::SelectState {
        object_id: "baby_monitor_sensitivity".into(),
        state: state.into(),
    };
    d.ha(HaCommand::Select {
        object_id: "baby_monitor_sensitivity".into(),
        state: "High".into(),
    })
    .await;
    assert_eq!(
        d.brain.settings.baby_monitor_sensitivity,
        Some(Sensitivity::High)
    );
    d.expect(&[select("High")]);
    // An unknown choice changes nothing and puts the select back.
    d.ha(HaCommand::Select {
        object_id: "baby_monitor_sensitivity".into(),
        state: "Loud".into(),
    })
    .await;
    assert_eq!(
        d.brain.settings.baby_monitor_sensitivity,
        Some(Sensitivity::High)
    );
    d.expect(&[select("High")]);
}

#[tokio::test]
async fn a_confirmation_nobody_presses_ends_on_its_own() {
    let mut d = Device::new();
    let (pressed, press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() + Duration::from_secs(60),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    assert!(d.brain.presence.is_some());
    // The asker went away: nothing waits for the press any more.
    drop(press);
    d.brain.tick().await;
    assert!(d.brain.presence.is_none());

    let (pressed, _press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now(),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    d.brain.tick().await;
    assert!(d.brain.presence.is_none(), "the minute is over");
}

#[tokio::test]
async fn the_ring_stops_when_the_waiting_side_goes_away() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    let (pressed, press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() + Duration::from_secs(60),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::Confirm);
    // The confirmation was canceled or stopped: the next tick ends the ring,
    // not the next button event.
    drop(press);
    d.brain.tick().await;
    d.brain.refresh();
    assert_ne!(d.brain.leds.borrow().base, Effect::Confirm);

    let (pressed, _press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() - Duration::from_millis(1),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    d.brain.tick().await;
    d.brain.refresh();
    assert_ne!(d.brain.leds.borrow().base, Effect::Confirm);
}

#[tokio::test]
async fn announcement_reports_completion() {
    let mut d = Device::new();
    d.ha(HaCommand::Announce {
        media_id: "http://ha.test/announce".into(),
        text: String::new(),
        preannounce_media_id: String::new(),
        start_conversation: false,
    })
    .await;
    assert_eq!(d.brain.phase, Phase::Speaking);
    d.expect(&[]);
    let token = d.brain.playback.as_ref().unwrap().0;
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.expect(&[DeviceEvent::AnnounceFinished { success: true }]);
    assert_eq!(d.brain.phase, Phase::Idle);
}

fn media_announcement(url: &str) -> HaCommand {
    HaCommand::MediaPlayer {
        command: None,
        volume: None,
        media_url: Some(url.into()),
        announcement: true,
    }
}

/// An automation that announces as listening starts, a sound of its own
/// for the wake sound, ended every request (discussion #3).
#[tokio::test]
async fn a_media_announcement_waits_for_the_request_and_plays_after_the_reply() {
    let mut d = Device::new();
    d.listen().await;
    d.ha(media_announcement("http://ha.test/chime.wav")).await;
    assert!(matches!(d.brain.phase, Phase::Listening(_)));
    assert!(d.brain.shared.streaming.load(Ordering::SeqCst));
    d.expect(&[]);

    let token = d.reply().await;
    d.voice(VoiceEventType::RunEnd, &[]).await;
    assert!(matches!(d.brain.playback, Some((_, PlaybackKind::Tts, _))));
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.expect(&[
        DeviceEvent::AnnounceFinished { success: true },
        voice_event("finished"),
    ]);
    assert!(matches!(
        d.brain.playback,
        Some((_, PlaybackKind::MediaAnnounce, _))
    ));
    assert!(d.brain.held_announcements.is_empty());
}

#[tokio::test]
async fn media_stop_drops_the_held_announcements() {
    let mut d = Device::new();
    d.listen().await;
    d.ha(media_announcement("http://ha.test/doorbell.mp3"))
        .await;
    d.ha(HaCommand::MediaPlayer {
        command: Some(MediaPlayerCommand::Stop),
        volume: None,
        media_url: None,
        announcement: false,
    })
    .await;
    assert!(d.brain.held_announcements.is_empty());
    assert!(matches!(d.brain.phase, Phase::Listening(_)));
}

#[tokio::test]
async fn connected_client_owns_the_wake_word_selection() {
    let mut d = Device::new();
    d.brain.clients = 1;
    let (tx, rx) = oneshot::channel();
    let patch = SettingsPatch {
        wake_words: Some(vec!["hey_jarvis_v0.1".into()]),
        ..Default::default()
    };
    d.brain
        .handle(Input::Api(ApiCommand::UpdateSettings(patch, tx)))
        .await;
    assert_eq!(
        rx.await.unwrap().unwrap_err(),
        "Home Assistant chooses the wake words while it is connected. Choose them on this satellite's device page there."
    );
    d.expect(&[]);
}

#[tokio::test]
async fn mute_interrupts_listening() {
    let mut d = Device::new();
    d.listen().await;
    d.ha(HaCommand::MuteSwitch(true)).await;
    d.expect(&[
        voice_event("stopped"),
        DeviceEvent::VoiceStop,
        DeviceEvent::MuteState(true),
    ]);
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!d.brain.shared.streaming.load(Ordering::SeqCst));
}

#[tokio::test]
async fn opening_the_latch_also_clears_the_software_mute_and_saves_it() {
    let mut d = Device::new();
    d.ha(HaCommand::MuteSwitch(true)).await;
    d.brain.handle(Input::Privacy(true)).await;
    d.brain.local.pending_mute = true;
    assert!(d.brain.settings.muted);

    d.brain.handle(Input::Privacy(false)).await;

    assert!(!d.brain.muted());
    assert!(!d.brain.local.pending_mute);
    assert!(!d.brain.settings.muted);
    assert!(!d.brain.shared.muted.load(Ordering::SeqCst));
}

#[tokio::test]
async fn closing_the_latch_leaves_the_software_mute_alone() {
    let mut d = Device::new();
    d.ha(HaCommand::MuteSwitch(true)).await;

    d.brain.handle(Input::Privacy(true)).await;
    assert!(d.brain.sw_muted);
    d.brain.handle(Input::Privacy(false)).await;
    d.ha(HaCommand::MuteSwitch(true)).await;
    d.brain.handle(Input::Privacy(false)).await;

    assert!(
        d.brain.sw_muted,
        "a reading that is no change keeps a saved mute"
    );
}

#[tokio::test]
async fn thinking_times_out_on_tick() {
    let mut d = Device::new();
    d.brain.phase = Phase::Thinking(Instant::now() - THINK_TIMEOUT - Duration::from_secs(1));
    d.brain.tick().await;
    d.expect(&[voice_event("stopped"), DeviceEvent::VoiceStop]);
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[test]
fn the_mdns_record_follows_the_satellite_group() {
    const ID: &str = "00112233445566778899aabbccddeeff";
    let mut mdns = Some(pinna_esphome::DeviceConfig::new(
        "pinna-test",
        [2, 0, 0, 0, 0, 1],
    ));
    let mut publish = |group: Option<&str>| {
        group_record_changed(&mut mdns, group.map(str::to_owned)).map(|dc| dc.group)
    };
    // The record at boot already says what the group says: nothing to do.
    assert_eq!(publish(None), None);
    // Each change is published once, and an unchanged record never again.
    for group in [Some(""), Some(ID), Some(""), None] {
        assert_eq!(publish(group), Some(group.map(str::to_owned)), "{group:?}");
        assert_eq!(publish(group), None, "{group:?}");
    }
    assert_eq!(mdns.unwrap().group, None);

    // Without mDNS there is no record to write.
    let mut off = None;
    assert!(group_record_changed(&mut off, Some(ID.into())).is_none());
    assert!(off.is_none());
}

/// The run loop rewrites the record when the standalone service publishes
/// another group, and only then (ADR 0026).
#[tokio::test]
async fn the_run_loop_rewrites_the_record_when_the_group_changes() {
    use crate::group::{Joined, Persisted, seal::Key};
    use crate::standalone::AssistLive;
    const ID: &str = "00112233445566778899aabbccddeeff";

    let Device {
        mut brain,
        events: _events,
        _dir,
    } = Device::new();
    let (live, live_rx) = watch::channel(Arc::new(AssistLive::empty()));
    brain.local = local::Local::new(live_rx, Arc::new(local::NoopSpawner));
    brain.opts.mdns = Some(pinna_esphome::DeviceConfig::new(
        "pinna-test",
        [2, 0, 0, 0, 0, 1],
    ));
    let (written_tx, mut written) = mpsc::unbounded_channel();
    brain.mdns_writer = crate::identity::RecordWriter::with(move |dc| {
        let _ = written_tx.send(dc.group.clone());
        Ok(())
    });
    let publish = |group: Persisted| {
        live.send_replace(Arc::new(AssistLive {
            group,
            ..AssistLive::empty()
        }));
    };
    let on = Persisted {
        on: true,
        ..Persisted::default()
    };
    let in_group = Persisted {
        joined: Some(Joined {
            id: ID.into(),
            key: Key::new([9; 32]),
            members: Vec::new(),
        }),
        ..on.clone()
    };

    let (_inputs, inputs_rx) = mpsc::channel(8);
    tokio::select! {
        () = brain.run(inputs_rx) => panic!("the Brain stopped"),
        () = async {
            const WRITE: Duration = Duration::from_secs(5);
            publish(on.clone());
            let record = tokio::time::timeout(WRITE, written.recv()).await;
            assert_eq!(record.unwrap(), Some(Some(String::new())));
            publish(in_group.clone());
            let record = tokio::time::timeout(WRITE, written.recv()).await;
            assert_eq!(record.unwrap(), Some(Some(ID.to_owned())));
            // The same group published again rewrites nothing: the loop
            // passes at least twice a second.
            publish(in_group.clone());
            let quiet = tokio::time::timeout(Duration::from_millis(700), written.recv()).await;
            assert!(quiet.is_err(), "an unchanged record was written");
            publish(Persisted::default());
            let record = tokio::time::timeout(WRITE, written.recv()).await;
            assert_eq!(record.unwrap(), Some(None));
        } => {}
    }
}

/// Home Assistant's *Group messages* switch (ADR 0026): it reports the
/// setting when Home Assistant connects, and a change is saved and echoed.
#[tokio::test]
async fn group_messages_is_a_home_assistant_switch() {
    let mut d = Device::new();
    let state = |on| DeviceEvent::SwitchState {
        object_id: "group_messages".into(),
        on,
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&state(true)), "{events:?}");

    d.ha(HaCommand::Switch {
        object_id: "group_messages".into(),
        on: false,
    })
    .await;
    d.expect(&[state(false)]);
    assert!(!d.brain.settings.group_messages());
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("group_messages = false"), "{saved}");
}

/// Home Assistant's *Calls* switch (ADR 0037): it reports the setting when
/// Home Assistant connects, and a change is saved and echoed.
#[tokio::test]
async fn calls_is_a_home_assistant_switch() {
    let mut d = Device::new();
    let state = |on| DeviceEvent::SwitchState {
        object_id: "calls".into(),
        on,
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&state(true)), "{events:?}");

    d.ha(HaCommand::Switch {
        object_id: "calls".into(),
        on: false,
    })
    .await;
    d.expect(&[state(false)]);
    assert!(!d.brain.settings.calls());
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("calls = false"), "{saved}");
}

/// Home Assistant's *Include in the statistics* switch (ADR 0039): on until
/// switched off, and the dashboard's change reaches Home Assistant.
#[tokio::test]
async fn include_in_the_statistics_is_a_home_assistant_switch() {
    let mut d = Device::new();
    let state = |on| DeviceEvent::SwitchState {
        object_id: "include_in_statistics".into(),
        on,
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&state(true)), "{events:?}");

    d.ha(HaCommand::Switch {
        object_id: "include_in_statistics".into(),
        on: false,
    })
    .await;
    d.expect(&[state(false)]);
    assert!(!d.brain.settings.include_in_statistics());
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("include_in_statistics = false"), "{saved}");

    // From the dashboard.
    d.brain
        .update_settings(SettingsPatch {
            include_in_statistics: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    d.expect(&[state(true)]);
    assert!(d.brain.settings.include_in_statistics());
}

/// Choosing UTC is kept as the owner's zone, though the clock already runs on
/// it: reminders need a zone the owner chose (ADR 0047).
#[tokio::test]
async fn a_chosen_utc_time_zone_is_kept() {
    let mut d = Device::new();
    assert_eq!(d.brain.settings.time_zone, None);
    d.brain
        .update_settings(SettingsPatch {
            time_zone: Some("UTC".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(d.brain.settings.time_zone.as_deref(), Some("UTC"));
}

/// Home Assistant's *Install updates* select and the window's two times
/// (ADR 0022): they report the setting when Home Assistant connects, a change
/// is saved and echoed, and a window without length is refused.
#[tokio::test]
async fn install_updates_and_the_window_are_home_assistant_entities() {
    let mut d = Device::new();
    let mode = |label: &str| DeviceEvent::SelectState {
        object_id: "install_updates".into(),
        state: label.into(),
    };
    let time = |object_id: &str, hour, minute| DeviceEvent::TimeState {
        object_id: object_id.into(),
        hour,
        minute,
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&mode("Manually")), "{events:?}");
    assert!(events.contains(&time("install_window_start", 3, 0)));
    assert!(events.contains(&time("install_window_end", 5, 0)));

    d.ha(HaCommand::Select {
        object_id: "install_updates".into(),
        state: "Automatically".into(),
    })
    .await;
    d.expect(&[mode("Automatically")]);
    d.ha(HaCommand::TimeOfDay {
        object_id: "install_window_end".into(),
        hour: 1,
        minute: 30,
        second: 0,
    })
    .await;
    d.expect(&[
        time("install_window_start", 3, 0),
        time("install_window_end", 1, 30),
    ]);
    // Start equal to end has no length: the entity shows the old time again.
    d.ha(HaCommand::TimeOfDay {
        object_id: "install_window_start".into(),
        hour: 1,
        minute: 30,
        second: 0,
    })
    .await;
    d.expect(&[
        time("install_window_start", 3, 0),
        time("install_window_end", 1, 30),
    ]);
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(
        saved.contains("install_updates = \"automatically\""),
        "{saved}"
    );
    assert!(
        saved.contains("install_window_start = \"03:00\""),
        "{saved}"
    );
    assert!(saved.contains("install_window_end = \"01:30\""), "{saved}");
}

/// Home Assistant's *Wake sound tone* and *Timer alarm sound* selects (ADR
/// 0007): they report the choice when Home Assistant connects, a change is
/// saved and echoed, and a change plays the chosen sound once while the
/// satellite is quiet, as a cue. A change during a request plays nothing and
/// leaves the request running.
#[tokio::test]
async fn the_sounds_are_home_assistant_selects_that_preview_when_quiet() {
    let mut d = Device::new();
    let tone = |label: &str| DeviceEvent::SelectState {
        object_id: "wake_sound_tone".into(),
        state: label.into(),
    };
    let alarm = |label: &str| DeviceEvent::SelectState {
        object_id: "timer_alarm_sound".into(),
        state: label.into(),
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&tone("Soft")), "{events:?}");
    assert!(events.contains(&alarm("Beeps")), "{events:?}");

    // The one sound that plays now, as a cue: it ends without a ring.
    let cue = |d: &Device| {
        let (token, kind, _) = d.brain.playback.as_ref().expect("the sound plays");
        assert!(matches!(kind, PlaybackKind::Cue), "{kind:?}");
        *token
    };
    // Quiet: the chosen sound plays.
    d.ha(HaCommand::Select {
        object_id: "wake_sound_tone".into(),
        state: "Low".into(),
    })
    .await;
    d.expect(&[tone("Low")]);
    assert_eq!(d.brain.settings.wake_sound_tone, Some(WakeSoundTone::Low));
    let token = cue(&d);
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.ha(HaCommand::Select {
        object_id: "timer_alarm_sound".into(),
        state: "Bell".into(),
    })
    .await;
    d.expect(&[alarm("Bell")]);
    assert_eq!(
        d.brain.settings.timer_alarm_sound,
        Some(TimerAlarmSound::Bell)
    );
    let token = cue(&d);
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    assert!(d.brain.ringing.is_none());

    // An unknown label is refused: the select shows the setting again.
    d.ha(HaCommand::Select {
        object_id: "wake_sound_tone".into(),
        state: "Loud".into(),
    })
    .await;
    d.expect(&[tone("Low")]);
    assert_eq!(d.brain.settings.wake_sound_tone, Some(WakeSoundTone::Low));
    assert!(d.brain.playback.is_none());

    // A request runs: the choice is kept, nothing plays, the request goes on.
    d.listen().await;
    d.ha(HaCommand::Select {
        object_id: "timer_alarm_sound".into(),
        state: "Chimes".into(),
    })
    .await;
    d.expect(&[alarm("Chimes")]);
    assert_eq!(
        d.brain.settings.timer_alarm_sound,
        Some(TimerAlarmSound::Chimes)
    );
    assert!(d.brain.playback.is_none());
    assert!(matches!(d.brain.phase, Phase::Listening(_)));
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("wake_sound_tone = \"low\""), "{saved}");
    assert!(saved.contains("timer_alarm_sound = \"chimes\""), "{saved}");
}

// --- Sendspin (ADR 0027) -----------------------------------------------------

use crate::sendspin::{Asked, Control, Report};
use pinna_esphome::MediaPlayerCommand;

impl Device {
    /// With a stand-in for the Sendspin service that answers pause, play and
    /// stop with `controls`, as `run` would start the service.
    fn with_sendspin(
        controls: bool,
    ) -> (Self, watch::Sender<Report>, mpsc::UnboundedReceiver<Asked>) {
        let mut d = Self::new();
        let (handle, report, asked) = crate::sendspin::fake(controls);
        d.brain.sendspin = Some(handle);
        d.brain.sendspin_report = report.subscribe();
        d.brain.sendspin_available = true;
        (d, report, asked)
    }

    async fn media(&mut self, command: Option<MediaPlayerCommand>, volume: Option<f32>) {
        self.ha(HaCommand::MediaPlayer {
            command,
            volume,
            media_url: None,
            announcement: false,
        })
        .await;
    }

    async fn lane(&mut self, state: MediaState) {
        self.brain.handle(Input::Media(state)).await;
    }

    /// A new report, and the run loop's answer to it.
    fn report(&mut self, report: &watch::Sender<Report>, change: impl FnOnce(&mut Report)) {
        report.send_modify(change);
        self.brain.update_media_state();
    }
}

/// What the Brain asked of the Sendspin service since the last call.
async fn asked(rx: &mut mpsc::UnboundedReceiver<Asked>) -> Vec<Asked> {
    // The stand-in's task takes what was sent once this task yields.
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// The media lane as it shows a Sendspin stream.
fn sendspin_stream(phase: MediaPhase) -> MediaState {
    MediaState {
        phase,
        url: Some(STREAM_URL.into()),
        source: "sendspin".into(),
        track: pinna_audio::Track {
            title: "Song".into(),
            artist: "Artist".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn radio(phase: MediaPhase) -> MediaState {
    MediaState {
        phase,
        url: Some("http://radio.test/live.mp3".into()),
        ..Default::default()
    }
}

/// The "Sendspin" switch: reported when Home Assistant connects, saved, and
/// handed to the service under the satellite's name, which a rename follows.
#[tokio::test]
async fn sendspin_is_a_home_assistant_switch() {
    let (mut d, _report, mut rx) = Device::with_sendspin(true);
    let state = |on| DeviceEvent::SwitchState {
        object_id: "sendspin".into(),
        on,
    };
    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let events: Vec<_> = std::iter::from_fn(|| d.events.try_recv().ok()).collect();
    assert!(events.contains(&state(false)), "{events:?}");

    d.ha(HaCommand::Switch {
        object_id: "sendspin".into(),
        on: true,
    })
    .await;
    d.expect(&[state(true)]);
    assert_eq!(asked(&mut rx).await, [Asked::Enable(Some("Test".into()))]);
    assert!(d.brain.snapshot().settings.sendspin);
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("sendspin = true"), "{saved}");

    let (reply, result) = oneshot::channel();
    d.brain
        .handle(Input::Api(ApiCommand::UpdateSettings(
            SettingsPatch {
                friendly_name: Some("Kitchen".into()),
                ..SettingsPatch::default()
            },
            reply,
        )))
        .await;
    result.await.unwrap().unwrap();
    assert_eq!(asked(&mut rx).await, [Asked::Rename("Kitchen".into())]);

    // The rename's own events (the friendly name) are not this test's.
    while d.events.try_recv().is_ok() {}
    d.ha(HaCommand::Switch {
        object_id: "sendspin".into(),
        on: false,
    })
    .await;
    d.expect(&[state(false)]);
    assert_eq!(asked(&mut rx).await, [Asked::Enable(None)]);
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("sendspin = false"), "{saved}");
}

/// Without a speaker the switch stays off, and the dashboard is told why.
#[tokio::test]
async fn sendspin_is_refused_without_a_speaker() {
    let mut d = Device::new();
    d.ha(HaCommand::Switch {
        object_id: "sendspin".into(),
        on: true,
    })
    .await;
    d.expect(&[DeviceEvent::SwitchState {
        object_id: "sendspin".into(),
        on: false,
    }]);
    let (reply, result) = oneshot::channel();
    d.brain
        .handle(Input::Api(ApiCommand::UpdateSettings(
            SettingsPatch {
                sendspin: Some(true),
                ..SettingsPatch::default()
            },
            reply,
        )))
        .await;
    assert_eq!(
        result.await.unwrap().unwrap_err(),
        "This satellite has no working speaker, so it can't play from Music Assistant. \
         Logs, under System, says why."
    );
    assert!(!d.brain.snapshot().settings.sendspin);
}

/// The server's time is the local monotonic time, a second on.
struct SameClock(Instant);

impl pinna_audio::ServerClock for SameClock {
    fn server_us(&self, local: Instant) -> Option<i64> {
        Some(local.saturating_duration_since(self.0).as_micros() as i64 + 1_000_000)
    }

    fn rate(&self) -> f64 {
        1.0
    }
}

/// Pause while a Sendspin stream plays pauses the whole group through the
/// server (ADR 0027 §14), and leaves the lane alone: the server ends the
/// stream. Only a server that can't take it has the lane pause, which ends the
/// stream here alone.
#[tokio::test]
async fn pause_while_sendspin_plays_goes_to_the_group_not_the_lane() {
    for controls in [true, false] {
        let (mut d, _report, mut rx) = Device::with_sendspin(controls);
        let speaker = Arc::new(Speaker::new(pinna_audio::SpeakerConfig::new(
            pinna_audio::Backend::WavFile(d._dir.path().join("out.wav")),
        )));
        d.brain.speaker = Some(speaker.clone());
        let clock = Arc::new(SameClock(Instant::now()));
        let sink = speaker.media().begin_timed("sendspin", clock.clone());
        let start = pinna_audio::ServerClock::server_us(&*clock, Instant::now()).unwrap() + 300_000;
        for i in 0..40 {
            sink.push(start + i * 50_000, 48_000, vec![0; 2 * 2_400])
                .unwrap();
        }
        let mut state = sink.state();
        tokio::time::timeout(
            Duration::from_secs(2),
            state.wait_for(|s| *s == pinna_audio::TimedState::Playing),
        )
        .await
        .expect("plays")
        .unwrap();
        let lane = speaker.media().state().borrow().clone();
        d.lane(lane).await;

        d.media(Some(MediaPlayerCommand::Pause), None).await;

        assert_eq!(asked(&mut rx).await, [Asked::Control(Control::Pause)]);
        let paused = tokio::time::timeout(
            Duration::from_millis(500),
            state
                .wait_for(|s| *s == pinna_audio::TimedState::Ended(pinna_audio::EndReason::Paused)),
        )
        .await
        .is_ok();
        assert_eq!(paused, !controls, "the lane paused it");
    }
}

/// A paused group shows as Paused, with what it played, and Play resumes the
/// group; stop goes to it too.
#[tokio::test]
async fn a_paused_sendspin_group_shows_paused_and_play_resumes_it() {
    let (mut d, report, mut rx) = Device::with_sendspin(true);
    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    // The server ended the stream; then its group says it stopped.
    d.lane(MediaState::default()).await;
    assert_eq!(d.brain.media_state, MediaPlayerStateKind::Idle);
    d.report(&report, |r| r.group_paused = true);

    assert_eq!(d.brain.media_state, MediaPlayerStateKind::Paused);
    let m = d.brain.snapshot().media;
    assert_eq!(
        (m.source.as_str(), m.track.title.as_str(), m.stream),
        ("sendspin", "Song", false)
    );
    d.media(Some(MediaPlayerCommand::Play), None).await;
    assert_eq!(asked(&mut rx).await, [Asked::Control(Control::Play)]);
    d.media(Some(MediaPlayerCommand::Stop), None).await;
    assert_eq!(asked(&mut rx).await, [Asked::Control(Control::Stop)]);

    // The group plays elsewhere, or the connection ended: nothing to show.
    d.report(&report, |r| r.group_paused = false);
    assert_eq!(d.brain.media_state, MediaPlayerStateKind::Idle);
    assert_eq!(d.brain.snapshot().media.source, "");
    d.media(Some(MediaPlayerCommand::Play), None).await;
    assert!(asked(&mut rx).await.is_empty());
}

/// "Cancel request" stops what plays: a Sendspin stream's whole group.
#[tokio::test]
async fn cancel_request_stops_the_sendspin_group() {
    let (mut d, _report, mut rx) = Device::with_sendspin(true);
    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    d.ha(HaCommand::Button {
        object_id: "cancel_request".into(),
    })
    .await;
    assert_eq!(asked(&mut rx).await, [Asked::Control(Control::Stop)]);
}

/// Another source taking the lane while the group is paused leaves the
/// group, so that the group's next play doesn't cut it off (ADR 0027 §14).
#[tokio::test]
async fn another_source_leaves_a_paused_sendspin_group() {
    let (mut d, report, mut rx) = Device::with_sendspin(true);
    d.report(&report, |r| r.group_paused = true);
    // The group playing again is no other source.
    d.lane(sendspin_stream(MediaPhase::Buffering)).await;
    assert!(asked(&mut rx).await.is_empty());

    // A URL that is still opening hasn't taken the lane: one that fails to
    // open changes nothing (ADR 0011 §6).
    d.lane(radio(MediaPhase::Buffering)).await;
    assert!(asked(&mut rx).await.is_empty());
    d.lane(MediaState {
        error: Some("HTTP 404 Not Found".into()),
        ..radio(MediaPhase::Idle)
    })
    .await;
    assert!(asked(&mut rx).await.is_empty());

    d.lane(radio(MediaPhase::Playing)).await;
    assert_eq!(asked(&mut rx).await, [Asked::AnotherSource]);
    let m = d.brain.snapshot().media;
    assert_eq!(
        (m.state, m.source.as_str()),
        (MediaPlayerStateKind::Playing, "")
    );

    // Outside a paused group, a source is just a source.
    d.report(&report, |r| r.group_paused = false);
    d.lane(radio(MediaPhase::Playing)).await;
    assert!(asked(&mut rx).await.is_empty());
}

/// While Sendspin's stream plays, the media player's volume and mute are the
/// stream's own, which the server hears (ADR 0027 §15); the speaker's volume
/// stays where it is.
#[tokio::test]
async fn the_media_volume_is_sendspins_while_it_plays() {
    let (mut d, report, mut rx) = Device::with_sendspin(true);
    d.report(&report, |r| r.volume = 30);
    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    assert_eq!(d.brain.snapshot().media.volume, 30);

    d.media(None, Some(0.6)).await;
    d.report(&report, |r| r.volume = 60);
    d.media(Some(MediaPlayerCommand::VolumeUp), None).await;
    d.media(Some(MediaPlayerCommand::Mute), None).await;
    assert_eq!(
        asked(&mut rx).await,
        [Asked::Volume(60), Asked::Volume(65), Asked::Muted(true)]
    );
    d.report(&report, |r| r.muted = true);
    assert!(d.brain.snapshot().media.muted);
    assert_eq!((d.brain.settings.volume, d.brain.stream_volume), (50, 100));

    // Another source plays: the media player's volume is the speaker's again.
    d.lane(radio(MediaPhase::Playing)).await;
    let m = d.brain.snapshot().media;
    assert_eq!((m.volume, m.muted), (50, false));
    d.media(None, Some(0.2)).await;
    assert!(asked(&mut rx).await.is_empty());
    assert_eq!(d.brain.settings.volume, 20);
}

/// While the Sendspin group only waits paused, the media player's volume and
/// mute are the speaker's, as on any idle satellite: a volume set before an
/// announcement reaches the speaker, not the paused stream (ADR 0027 §15).
#[tokio::test]
async fn the_media_volume_is_the_speakers_while_the_sendspin_group_is_paused() {
    let (mut d, report, mut rx) = Device::with_sendspin(true);
    d.report(&report, |r| {
        r.volume = 30;
        r.muted = true;
    });
    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    d.lane(MediaState::default()).await;
    d.report(&report, |r| r.group_paused = true);
    assert_eq!(d.brain.media_state, MediaPlayerStateKind::Paused);
    let m = d.brain.snapshot().media;
    assert_eq!((m.volume, m.muted), (50, false));

    d.media(None, Some(0.2)).await;
    d.media(Some(MediaPlayerCommand::VolumeUp), None).await;
    d.media(Some(MediaPlayerCommand::Mute), None).await;
    assert!(asked(&mut rx).await.is_empty());
    assert_eq!(d.brain.settings.volume, 25);

    // The group plays again: the stream's own level is back.
    d.report(&report, |r| r.group_paused = false);
    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    let m = d.brain.snapshot().media;
    assert_eq!((m.volume, m.muted), (30, true));
}

#[tokio::test]
async fn a_recording_confirmation_shows_its_own_pattern_and_takes_the_press_the_same_way() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    let (pressed, press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() + Duration::from_secs(60),
            purpose: crate::auth::Purpose::Recording,
            pressed,
        }))
        .await;
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::ConfirmRecording);
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    press.await.expect("the press reached the confirmation");
    // It started no request.
    assert_eq!(d.brain.phase, Phase::Idle);
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::Idle);
}

#[tokio::test]
async fn a_recording_shows_listening_below_everything_and_leaves_the_phase_alone() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    let from = "192.168.1.9".parse().unwrap();
    d.brain
        .handle(Input::RecordingStarted {
            id: 1,
            until: Instant::now() + Duration::from_secs(30),
            from,
            kind: RecordingKind::Audio,
        })
        .await;
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::Listening);
    assert_eq!(d.brain.phase, Phase::Idle);
    let s = d.brain.snapshot();
    assert_eq!(s.phase, pinna_api::Phase::PHASE_IDLE);
    assert_eq!(s.recording.map(|r| r.from), Some(from));

    // Muted keeps its own pattern.
    d.brain.sw_muted = true;
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::Muted);
    d.brain.sw_muted = false;

    // The wake word still starts a request, which shows its own pattern.
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    assert!(matches!(d.brain.phase, Phase::Starting(_)));
    d.brain.refresh();
    assert!(d.brain.snapshot().recording.is_some());

    // Another recording's end doesn't end this one; its own does.
    d.brain.handle(Input::RecordingEnded { id: 2 }).await;
    assert!(d.brain.recording.is_some());
    d.brain.handle(Input::RecordingEnded { id: 1 }).await;
    assert!(d.brain.recording.is_none());
    assert!(d.brain.snapshot().recording.is_none());
}

/// An enrollment running: its recording on the Brain's taps, and the Brain
/// told. The recording is kept for the test to read how it ended.
async fn enrolling(d: &mut Device) -> crate::recording::Recording {
    let (tx, _inputs) = mpsc::channel(8);
    let recorder = crate::recording::Recorder::new(
        d.brain.shared.clone(),
        tx,
        watch::channel(Snapshot::default()).1,
        None,
    );
    let from = "192.168.1.9".parse().unwrap();
    let recording = recorder
        .start_kind(from, 30, RecordingKind::Enrollment)
        .await
        .unwrap();
    d.brain
        .handle(Input::RecordingStarted {
            id: 1,
            until: Instant::now() + Duration::from_secs(30),
            from,
            kind: RecordingKind::Enrollment,
        })
        .await;
    d.brain.refresh();
    recording
}

async fn how_it_ended(mut recording: crate::recording::Recording) -> crate::recording::Finish {
    match recording.step().await {
        crate::recording::Step::Ended(finish) => finish,
        crate::recording::Step::Chunk(_) => panic!("it still runs"),
    }
}

#[tokio::test]
async fn an_enrollment_shows_listening_and_pauses_the_wake_word() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    let _recording = enrolling(&mut d).await;
    assert_eq!(d.brain.leds.borrow().base, Effect::Listening);
    assert_eq!(d.brain.snapshot().phase, pinna_api::Phase::PHASE_IDLE);
    assert_eq!(
        d.brain.snapshot().recording.map(|r| r.kind),
        Some(RecordingKind::Enrollment)
    );
    // The detector is gated off, and a wake that comes anyway starts nothing.
    assert!(!d.brain.shared.wake_enabled.load(Ordering::SeqCst));
    d.wake().await;
    assert_eq!(d.brain.phase, Phase::Idle);
    // An audio recording leaves the wake word alone.
    d.brain.handle(Input::RecordingEnded { id: 1 }).await;
    d.brain.refresh();
    d.wake().await;
    assert!(matches!(d.brain.phase, Phase::Starting(_)));
}

#[tokio::test]
async fn a_press_of_action_ends_an_enrollment_and_does_nothing_else() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    let recording = enrolling(&mut d).await;
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    let finish = how_it_ended(recording).await;
    assert_eq!(
        finish.reason,
        pinna_api::RecordingEnd::RECORDING_END_STOPPED
    );
    assert_eq!(finish.detail, "Someone pressed Action.");
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn an_alarm_or_an_announcement_that_arrives_ends_an_enrollment_and_plays() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    let recording = enrolling(&mut d).await;
    d.ha(HaCommand::Announce {
        media_id: "http://ha.test/announce".into(),
        text: String::new(),
        preannounce_media_id: String::new(),
        start_conversation: false,
    })
    .await;
    d.brain.refresh();
    let finish = how_it_ended(recording).await;
    assert_eq!(
        finish.reason,
        pinna_api::RecordingEnd::RECORDING_END_STOPPED
    );
    assert!(finish.detail.contains("announcement"), "{}", finish.detail);
    assert_eq!(d.brain.phase, Phase::Speaking, "it plays");

    let mut d = Device::new();
    d.brain.boot_done = true;
    let recording = enrolling(&mut d).await;
    d.ha(HaCommand::Timer {
        event: TimerEventType::Finished,
        id: "tea".into(),
        name: "Tea".into(),
        total_seconds: 10,
        seconds_left: 0,
        is_active: false,
    })
    .await;
    d.brain.refresh();
    let finish = how_it_ended(recording).await;
    assert!(finish.detail.contains("alarm"), "{}", finish.detail);
    assert!(d.brain.snapshot().alarm_ringing, "it rings");
}

#[tokio::test]
async fn the_snapshot_says_when_the_satellite_is_quiet() {
    let mut d = Device::new();
    assert!(d.brain.snapshot().quiet);
    d.ha(HaCommand::Announce {
        media_id: "http://ha.test/announce".into(),
        text: String::new(),
        preannounce_media_id: String::new(),
        start_conversation: false,
    })
    .await;
    assert!(!d.brain.snapshot().quiet);
}

#[tokio::test]
async fn a_recording_nobody_ended_is_forgotten_after_its_time_and_a_grace() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    d.brain
        .handle(Input::RecordingStarted {
            id: 1,
            until: Instant::now() - crate::recording::BRAIN_GRACE - Duration::from_millis(1),
            from: "192.168.1.9".parse().unwrap(),
            kind: RecordingKind::Audio,
        })
        .await;
    d.brain.tick().await;
    assert!(d.brain.recording.is_none());
}

/// The Debugging binary sensor (ADR 0036): it follows what the timeline tells
/// the Brain, is part of the status, and is sent again when Home Assistant
/// connects.
#[tokio::test]
async fn debugging_is_a_binary_sensor_and_part_of_the_status() {
    let mut d = Device::new();
    let state = |state| DeviceEvent::BinarySensorState {
        object_id: "debugging".into(),
        state,
    };
    let now = Instant::now();
    let snapshot = DebuggingSnapshot {
        until: now + Duration::from_secs(900),
        levels_until: Some(now + Duration::from_secs(900)),
        text_until: None,
    };
    d.brain.handle(Input::Debugging(Some(snapshot))).await;
    d.expect(&[state(true)]);
    assert_eq!(d.brain.snapshot().debugging, Some(snapshot));

    d.ha(HaCommand::ClientConnected {
        peer: "192.0.2.1:6053".into(),
    })
    .await;
    let mut events = Vec::new();
    while let Ok(event) = d.events.try_recv() {
        events.push(event);
    }
    assert!(events.contains(&state(true)), "{events:?}");

    d.brain.handle(Input::Debugging(None)).await;
    d.expect(&[state(false)]);
    assert_eq!(d.brain.snapshot().debugging, None);
}

/// The events the timeline kept, as (kind, detail).
fn timeline_kept(t: &crate::timeline::Timeline) -> Vec<(i32, String)> {
    t.backlog()
        .batches
        .into_iter()
        .flat_map(|b| b.events)
        .map(|e| (e.kind.to_i32(), e.detail))
        .collect()
}

fn kind(kind: crate::timeline::EventKind) -> i32 {
    use buffa::Enumeration as _;
    use pinna_api::TimelineEventKind as K;
    match kind {
        crate::timeline::EventKind::Phase => K::TIMELINE_EVENT_KIND_PHASE,
        crate::timeline::EventKind::Run => K::TIMELINE_EVENT_KIND_RUN,
        crate::timeline::EventKind::Interrupted => K::TIMELINE_EVENT_KIND_INTERRUPTED,
        crate::timeline::EventKind::HomeAssistant => K::TIMELINE_EVENT_KIND_HOME_ASSISTANT,
        _ => unreachable!("not used by these tests"),
    }
    .to_i32()
}

fn kept_of(t: &crate::timeline::Timeline, k: crate::timeline::EventKind) -> Vec<String> {
    timeline_kept(t)
        .into_iter()
        .filter(|(n, _)| *n == kind(k))
        .map(|(_, d)| d)
        .collect()
}

#[tokio::test]
async fn the_timeline_hears_each_phase_change_once_and_the_runs_milestones() {
    use crate::timeline::EventKind;
    let t = crate::timeline::for_this_test();
    t.start("127.0.0.1".parse().unwrap(), 15, false, false);
    let mut d = Device::new();
    // The run loop refreshes after each input.
    d.listen().await;
    d.brain.refresh();
    d.brain.refresh();
    d.voice(VoiceEventType::SttVadEnd, &[]).await;
    d.brain.refresh();
    d.voice(VoiceEventType::TtsEnd, &[("url", "http://ha.test/reply")])
        .await;
    let token = d.brain.playback.as_ref().unwrap().0;
    d.brain.handle(Input::PlaybackStarted { token }).await;
    d.brain.refresh();
    d.voice(VoiceEventType::RunEnd, &[]).await;
    d.brain
        .handle(Input::PlaybackDone { token, ok: true })
        .await;
    d.brain.refresh();
    assert_eq!(
        kept_of(&t, EventKind::Phase),
        ["listening", "thinking", "speaking", "idle"]
    );
    assert_eq!(
        kept_of(&t, EventKind::Run),
        ["wake_word", "listening", "thinking", "replying", "finished"]
    );
    // The event type only, never its data (the reply's address).
    let ha = kept_of(&t, EventKind::HomeAssistant);
    assert!(ha.contains(&"tts-end".to_owned()), "{ha:?}");
    assert!(ha.iter().all(|d| !d.contains("ha.test")), "{ha:?}");
}

#[tokio::test]
async fn the_wake_word_interrupting_a_reply_is_an_interruption() {
    use crate::timeline::EventKind;
    let t = crate::timeline::for_this_test();
    t.start("127.0.0.1".parse().unwrap(), 15, false, false);
    let mut d = Device::new();
    d.listen().await;
    d.reply().await;
    d.wake().await;
    assert_eq!(kept_of(&t, EventKind::Interrupted), ["wake word"]);
}

#[tokio::test]
async fn nothing_reaches_the_timeline_while_debugging_is_off() {
    let t = crate::timeline::for_this_test();
    let mut d = Device::new();
    d.listen().await;
    d.reply().await;
    d.wake().await;
    d.brain.refresh();
    assert!(timeline_kept(&t).is_empty());
}

#[tokio::test]
async fn the_setup_hotspot_shows_on_the_ring_and_changes_nothing_else() {
    let mut d = Device::new();
    d.brain.boot_done = true;
    d.brain.refresh();
    assert!(!d.brain.leds.borrow().setup);

    d.brain.handle(Input::Hotspot(true)).await;
    d.brain.refresh();
    assert!(d.brain.leds.borrow().setup);
    assert_eq!(d.brain.leds.borrow().base, Effect::Idle);
    assert_eq!(d.brain.phase, Phase::Idle);
    d.expect(&[]);

    d.brain.handle(Input::Hotspot(false)).await;
    d.brain.refresh();
    assert!(!d.brain.leds.borrow().setup);
}

// --- the Action button's gestures (ADR 0048) ----------------------------------

async fn action(d: &mut Device, ev: fn(Button) -> ButtonEvent) {
    d.brain.handle(Input::Button(ev(Button::Action))).await;
}

/// A device that Home Assistant listens to, with `gesture` set to `action`.
fn with_gesture(gesture: Gesture, action: ButtonAction) -> Device {
    let mut d = Device::new();
    d.brain.voice_subscribed = true;
    d.brain.settings.set_gesture(gesture, action, None);
    d
}

fn flashed_red(d: &Device) -> bool {
    matches!(d.brain.leds.borrow().overlay, Some((Effect::Error, _)))
}

#[tokio::test]
async fn by_default_a_press_starts_its_request_at_press_down() {
    let mut d = with_gesture(Gesture::Press, ButtonAction::Request);
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[
        event("action", "press"),
        last_speaker(""),
        start(&d.brain.conversation_id, None),
    ]);
    assert!(d.brain.action_gesture.is_none());
}

#[tokio::test]
async fn with_a_double_press_action_a_single_press_acts_once_no_second_press_came() {
    let mut d = with_gesture(Gesture::DoublePress, ButtonAction::Mute);
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[event("action", "press")]);
    let due = d
        .brain
        .action_deadline()
        .expect("it waits for a second press");

    // Not yet.
    d.brain.action_timeout(due - Duration::from_millis(1)).await;
    d.expect(&[]);
    d.brain.action_timeout(due).await;
    d.expect(&[last_speaker(""), start(&d.brain.conversation_id, None)]);
    assert!(d.brain.action_deadline().is_none());
}

#[tokio::test]
async fn a_double_press_runs_its_action_and_starts_no_request() {
    let mut d = with_gesture(Gesture::DoublePress, ButtonAction::Mute);
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::Release).await;
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[
        event("action", "press"),
        event("action", "double_press"),
        DeviceEvent::MuteState(true),
    ]);
    assert!(d.brain.sw_muted);
    assert!(d.brain.action_deadline().is_none());
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn a_hold_runs_its_action_while_held_and_a_tap_acts_at_the_release() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::Mute);
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press")]);
    action(&mut d, ButtonEvent::LongPress).await;
    d.expect(&[event("action", "long_press"), DeviceEvent::MuteState(true)]);
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[]);

    // Again, later: the software mute goes off.
    d.brain.last_press.clear();
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::LongPress).await;
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[
        event("action", "press"),
        event("action", "long_press"),
        DeviceEvent::MuteState(false),
    ]);

    // A tap starts its request when it is let go, not before.
    d.brain.last_press.clear();
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press")]);
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[last_speaker(""), start(&d.brain.conversation_id, None)]);
}

#[tokio::test]
async fn a_press_that_stops_an_alarm_is_no_gesture_and_its_hold_does_nothing() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::Mute);
    d.ha(HaCommand::Timer {
        event: TimerEventType::Finished,
        id: "tea".into(),
        name: "Tea".into(),
        total_seconds: 10,
        seconds_left: 0,
        is_active: true,
    })
    .await;
    while d.events.try_recv().is_ok() {}
    assert!(d.brain.snapshot().alarm_ringing);

    action(&mut d, ButtonEvent::Press).await;
    assert!(!d.brain.snapshot().alarm_ringing);
    action(&mut d, ButtonEvent::LongPress).await;
    action(&mut d, ButtonEvent::Release).await;
    d.expect(&[event("action", "press"), event("action", "long_press")]);
    assert!(!d.brain.sw_muted);
}

#[tokio::test]
async fn a_waiting_press_does_nothing_once_a_wake_word_started_a_request() {
    let mut d = with_gesture(Gesture::DoublePress, ButtonAction::Mute);
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::Release).await;
    let due = d.brain.action_deadline().unwrap();
    d.wake().await;
    let id = d.brain.conversation_id.clone();
    while d.events.try_recv().is_ok() {}

    d.brain.action_timeout(due).await;
    d.expect(&[]);
    assert_eq!(d.brain.conversation_id, id, "no second request");
}

#[tokio::test]
async fn a_confirmation_takes_the_second_press_and_the_first_does_nothing() {
    let mut d = with_gesture(Gesture::DoublePress, ButtonAction::Mute);
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::Release).await;
    let due = d.brain.action_deadline().unwrap();
    let (pressed, press) = oneshot::channel();
    d.brain
        .handle(Input::Presence(Presence {
            until: Instant::now() + Duration::from_secs(60),
            purpose: crate::auth::Purpose::Password,
            pressed,
        }))
        .await;
    action(&mut d, ButtonEvent::Press).await;
    press.await.expect("the press reached the confirmation");
    action(&mut d, ButtonEvent::Release).await;

    d.brain.action_timeout(due).await;
    d.expect(&[event("action", "press")]);
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!d.brain.sw_muted);
}

#[tokio::test]
async fn a_request_press_while_muted_flashes_red() {
    let mut d = with_gesture(Gesture::Press, ButtonAction::Request);
    d.brain.sw_muted = true;
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press")]);
    assert!(flashed_red(&d));
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn a_mute_press_turns_the_software_mute_off_but_not_the_hardware_one() {
    let mut d = with_gesture(Gesture::Press, ButtonAction::Mute);
    d.brain.sw_muted = true;
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press"), DeviceEvent::MuteState(false)]);
    assert!(!d.brain.muted());

    d.brain.hw_muted = true;
    d.brain.last_press.clear();
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press")]);
    assert!(flashed_red(&d));
    assert!(d.brain.muted());
    assert!(!d.brain.sw_muted);
}

#[tokio::test]
async fn play_or_pause_pauses_what_plays_and_flashes_red_with_nothing_to_play() {
    let (mut d, _report, mut rx) = Device::with_sendspin(true);
    d.brain
        .settings
        .set_gesture(Gesture::Press, ButtonAction::PlayPause, None);
    action(&mut d, ButtonEvent::Press).await;
    assert!(flashed_red(&d));
    assert!(asked(&mut rx).await.is_empty());

    d.lane(sendspin_stream(MediaPhase::Playing)).await;
    action(&mut d, ButtonEvent::Press).await;
    assert_eq!(asked(&mut rx).await, [Asked::Control(Control::Pause)]);
}

#[tokio::test]
async fn switch_mode_refuses_while_a_timer_is_set() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::SwitchMode);
    d.ha(HaCommand::Timer {
        event: TimerEventType::Started,
        id: "tea".into(),
        name: "Tea".into(),
        total_seconds: 600,
        seconds_left: 600,
        is_active: true,
    })
    .await;
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::LongPress).await;
    assert!(flashed_red(&d));
    assert_eq!(d.brain.mode(), Mode::HomeAssistant);
    assert_eq!(d.brain.snapshot().timers.len(), 1);
}

#[tokio::test]
async fn switch_mode_goes_to_home_assistant_and_is_saved() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::SwitchMode);
    d.brain.settings.mode = Mode::Standalone;
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::LongPress).await;
    assert_eq!(d.brain.mode(), Mode::HomeAssistant);
    assert!(!flashed_red(&d));
    let saved = std::fs::read_to_string(d._dir.path().join("settings.toml")).unwrap();
    assert!(saved.contains("action_hold = \"switch_mode\""), "{saved}");
    assert!(!saved.contains("mode = \"standalone\""), "{saved}");
}

#[tokio::test]
async fn switch_mode_to_standalone_needs_the_assistant_set_up() {
    let mut d = with_gesture(Gesture::Hold, ButtonAction::SwitchMode);
    action(&mut d, ButtonEvent::Press).await;
    action(&mut d, ButtonEvent::LongPress).await;
    assert!(flashed_red(&d));
    assert_eq!(d.brain.mode(), Mode::HomeAssistant);
}

#[tokio::test]
async fn prompt_does_nothing_in_home_assistant_mode() {
    let mut d = with_gesture(Gesture::Press, ButtonAction::Prompt);
    d.brain.settings.set_gesture(
        Gesture::Press,
        ButtonAction::Prompt,
        Some("What time is it?".into()),
    );
    action(&mut d, ButtonEvent::Press).await;
    d.expect(&[event("action", "press")]);
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!flashed_red(&d));
}

#[tokio::test]
async fn home_assistant_sets_a_gesture_and_gets_a_refusal_sent_back() {
    let mut d = Device::new();
    let select = |object_id: &str, state: &str| HaCommand::Select {
        object_id: object_id.into(),
        state: state.into(),
    };
    let state = |object_id: &str, state: &str| DeviceEvent::SelectState {
        object_id: object_id.into(),
        state: state.into(),
    };
    d.ha(select("action_hold", "Switch mode")).await;
    d.expect(&[state("action_hold", "Switch mode")]);
    assert_eq!(
        d.brain.gesture_action(Gesture::Hold),
        ButtonAction::SwitchMode
    );

    // Only Hold switches the mode, and Prompt needs a question first.
    d.ha(select("action_press", "Switch mode")).await;
    d.expect(&[state("action_press", "Start a request")]);
    d.ha(select("action_double_press", "Ask a question")).await;
    d.expect(&[state("action_double_press", "Nothing")]);

    d.brain.settings.set_gesture(
        Gesture::DoublePress,
        ButtonAction::Nothing,
        Some("What's on today?".into()),
    );
    d.ha(select("action_double_press", "Ask a question")).await;
    d.expect(&[state("action_double_press", "Ask a question")]);
}

#[tokio::test]
async fn an_update_without_a_question_for_prompt_is_refused() {
    let mut d = Device::new();
    let (tx, rx) = oneshot::channel();
    let patch = SettingsPatch {
        action_gestures: vec![(Gesture::Press, ButtonAction::Prompt, None)],
        ..Default::default()
    };
    d.brain
        .handle(Input::Api(ApiCommand::UpdateSettings(patch, tx)))
        .await;
    assert_eq!(
        rx.await.unwrap().unwrap_err(),
        "Type the question that the button asks."
    );
    assert_eq!(
        d.brain.gesture_action(Gesture::Press),
        ButtonAction::Request
    );
}

// --- Calls between members (ADR 0037) ------------------------------------------

use crate::call::Event as CallEvent;
use crate::call::machine::{Member as CallMember, Refusal};

const CALL: [u8; 16] = [7; 16];

fn kitchen() -> CallMember {
    CallMember {
        mac: "aa:bb:cc:dd:ee:ff".into(),
        name: "Kitchen".into(),
    }
}

/// Kitchen rings this satellite for call `CALL`; the answer is what the
/// Brain said.
async fn ring_from(d: &mut Device, everyone: bool) -> Result<(), Refusal> {
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Ring {
            from: kitchen(),
            id: CALL,
            everyone,
            reply,
        }))
        .await;
    answer.await.unwrap()
}

/// Kitchen's answer to this satellite's `PickUp`.
async fn connected(d: &mut Device) {
    d.brain
        .handle(Input::Call(CallEvent::PickUpResult {
            id: CALL,
            connected: true,
        }))
        .await;
}

/// A ring from Kitchen that this satellite answered with Action, connected.
async fn in_a_call(d: &mut Device) {
    let _live = in_a_group(d);
    ring_from(d, false).await.unwrap();
    action(d, ButtonEvent::Press).await;
    connected(d).await;
    d.brain.call_pressed = None;
}

#[tokio::test]
async fn action_answers_a_ring_and_its_hold_does_nothing_then_it_hangs_up() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    action(&mut d, ButtonEvent::Press).await;
    // The answer is a press of its own: its hold does nothing.
    action(&mut d, ButtonEvent::LongPress).await;
    action(&mut d, ButtonEvent::Release).await;
    connected(&mut d).await;
    assert_eq!(
        d.brain.snapshot().call.map(|c| c.phase),
        Some(crate::call::machine::Phase::Connected)
    );
    // Later, a press hangs up.
    d.brain.call_pressed = None;
    action(&mut d, ButtonEvent::Press).await;
    assert!(d.brain.snapshot().call.is_none());
}

#[tokio::test]
async fn a_second_press_after_a_call_press_does_nothing() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    action(&mut d, ButtonEvent::Press).await;
    connected(&mut d).await;
    // Within the double press window: no hang up, no gesture.
    action(&mut d, ButtonEvent::Press).await;
    assert!(d.brain.snapshot().call.is_some());
    assert!(d.brain.action_gesture.is_none());
}

#[tokio::test]
async fn the_wake_word_answers_a_ring_to_one_member_only() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    d.brain
        .handle(Input::Wake {
            id: "alexa_v0.1".into(),
            score: 0.9,
            level: -30.0,
        })
        .await;
    connected(&mut d).await;
    assert_eq!(
        d.brain.snapshot().call.map(|c| c.phase),
        Some(crate::call::machine::Phase::Connected)
    );

    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    ring_from(&mut d, true).await.unwrap();
    d.brain
        .handle(Input::Wake {
            id: "alexa_v0.1".into(),
            score: 0.9,
            level: -30.0,
        })
        .await;
    connected(&mut d).await;
    assert_eq!(
        d.brain.snapshot().call.map(|c| c.phase),
        Some(crate::call::machine::Phase::Ringing)
    );
}

#[tokio::test]
async fn the_wake_word_during_a_call_starts_no_request() {
    let mut d = Device::new();
    in_a_call(&mut d).await;
    d.brain
        .handle(Input::Wake {
            id: "alexa_v0.1".into(),
            score: 0.9,
            level: -30.0,
        })
        .await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(d.brain.local.run.is_none());
    assert!(d.brain.snapshot().call.is_some());
}

#[tokio::test]
async fn a_ring_is_refused_while_muted_busy_or_with_calls_off() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    d.brain.sw_muted = true;
    assert_eq!(ring_from(&mut d, false).await, Err(Refusal::Muted));
    d.brain.sw_muted = false;

    d.brain.ringing = Some(crate::voice::reminders::Ringing::timer(
        "tea",
        Instant::now(),
    ));
    assert_eq!(ring_from(&mut d, false).await, Err(Refusal::Busy));
    d.brain.ringing = None;

    d.brain.settings.calls = Some(false);
    assert_eq!(ring_from(&mut d, false).await, Err(Refusal::CallsOff));
    d.brain.settings.calls = None;

    assert_eq!(ring_from(&mut d, false).await, Ok(()));
    assert!(d.brain.snapshot().call.is_some());
}

#[tokio::test]
async fn mute_declines_a_ring_and_ends_a_call() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    d.brain.sw_muted = true;
    d.brain.apply_mute().await;
    assert!(d.brain.snapshot().call.is_none());

    d.brain.sw_muted = false;
    in_a_call(&mut d).await;
    d.brain.sw_muted = true;
    d.brain.apply_mute().await;
    assert!(d.brain.snapshot().call.is_none());
}

#[tokio::test]
async fn calls_off_ends_a_call() {
    let mut d = Device::new();
    in_a_call(&mut d).await;
    d.brain.set_calls(false).await;
    assert!(d.brain.snapshot().call.is_none());
}

#[tokio::test]
async fn the_dashboard_status_follows_ringing_then_connected_then_none() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    assert!(d.brain.snapshot().call.is_none());
    ring_from(&mut d, false).await.unwrap();
    assert_eq!(
        d.brain.snapshot().call.map(|c| c.phase),
        Some(crate::call::machine::Phase::Ringing)
    );
    action(&mut d, ButtonEvent::Press).await;
    connected(&mut d).await;
    assert_eq!(
        d.brain.snapshot().call.map(|c| c.phase),
        Some(crate::call::machine::Phase::Connected)
    );
    d.brain.call_pressed = None;
    action(&mut d, ButtonEvent::Press).await;
    assert!(d.brain.snapshot().call.is_none());
}

#[tokio::test]
async fn a_dial_to_a_member_answers_with_what_it_said() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    let id = d.brain.dialing.as_ref().unwrap().id;
    d.brain
        .handle(Input::Call(CallEvent::RingResult {
            mac: kitchen().mac,
            id,
            result: Err(Refusal::Busy),
        }))
        .await;
    let rung = answer.await.unwrap().unwrap();
    assert_eq!(rung.len(), 1);
    assert_eq!(rung[0].0.name, "Kitchen");
    assert_eq!(rung[0].1, Err(Refusal::Busy));
    assert!(d.brain.dialing.is_none());
}

#[tokio::test]
async fn a_dial_outside_standalone_mode_or_muted_is_refused() {
    let mut d = Device::new();
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    assert_eq!(answer.await.unwrap().unwrap_err(), Refusal::Mode);

    let _live = in_a_group(&mut d);
    d.brain.sw_muted = true;
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    assert_eq!(answer.await.unwrap().unwrap_err(), Refusal::Muted);
}

#[tokio::test]
async fn a_dial_beside_the_baby_monitor_or_with_the_group_off_is_refused() {
    let mut d = Device::new();
    d.brain.settings.mode = Mode::Standalone;
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    assert_eq!(answer.await.unwrap().unwrap_err(), Refusal::Unavailable);

    let _live = in_a_group(&mut d);
    d.brain.shared.baby_monitor.turn_on();
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    assert_eq!(answer.await.unwrap().unwrap_err(), Refusal::Busy);
    assert!(d.brain.dialing.is_none());
}

#[tokio::test]
async fn the_caller_counts_a_member_s_refusal_by_its_reason() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let (reply, answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    let id = d.brain.dialing.as_ref().unwrap().id;
    d.brain
        .handle(Input::Call(CallEvent::RingResult {
            mac: kitchen().mac,
            id,
            result: Err(Refusal::Password),
        }))
        .await;
    answer.await.unwrap().unwrap();
    let text = d.brain.shared.counters.calls_text();
    assert!(
        text.contains("pinna_calls_refused_total{reason=\"password\"} 1"),
        "{text}"
    );
}

#[tokio::test]
async fn leaving_standalone_mode_ends_a_call_as_calls_off() {
    let mut d = Device::new();
    let live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    action(&mut d, ButtonEvent::Press).await;
    connected(&mut d).await;
    d.brain.settings.mode = Mode::HomeAssistant;
    d.brain.call_checks(Instant::now());
    assert!(d.brain.snapshot().call.is_none());
    let text = d.brain.shared.counters.calls_text();
    assert!(
        text.contains("pinna_calls_ended_total{reason=\"calls_off\"} 1"),
        "{text}"
    );
    drop(live);
}

#[tokio::test]
async fn a_ring_with_the_group_off_is_refused_as_unavailable() {
    let mut d = Device::new();
    d.brain.settings.mode = Mode::Standalone;
    assert_eq!(ring_from(&mut d, false).await, Err(Refusal::Unavailable));
}

#[tokio::test]
async fn a_call_the_member_refused_stays_in_the_status_with_the_refusal() {
    let mut d = Device::new();
    let _live = in_a_group(&mut d);
    let (reply, _answer) = oneshot::channel();
    d.brain
        .handle(Input::Call(CallEvent::Dial {
            to: vec![kitchen()],
            everyone: false,
            reply,
        }))
        .await;
    let id = d.brain.dialing.as_ref().unwrap().id;
    d.brain
        .handle(Input::Call(CallEvent::RingResult {
            mac: kitchen().mac,
            id,
            result: Err(Refusal::Busy),
        }))
        .await;
    let snapshot = d.brain.snapshot();
    assert!(snapshot.call.is_none());
    let end = snapshot.call_end.unwrap();
    assert_eq!(end.reason, crate::call::EndReason::Refused);
    assert_eq!(end.refusal, Some(Refusal::Busy));
    assert_eq!(end.peer.unwrap().name, "Kitchen");
}

#[tokio::test]
async fn an_ended_call_stays_in_the_status_for_ten_seconds() {
    let mut d = Device::new();
    in_a_call(&mut d).await;
    action(&mut d, ButtonEvent::Press).await;
    let end = d.brain.snapshot().call_end.unwrap();
    assert_eq!(end.reason, crate::call::EndReason::HungUp);
    assert_eq!(end.refusal, None);

    d.brain.call_end.as_mut().unwrap().at =
        Instant::now() - crate::call::END_SHOWN - Duration::from_secs(1);
    assert!(d.brain.snapshot().call_end.is_none());
}

#[tokio::test]
async fn a_new_ring_replaces_the_ended_call() {
    let mut d = Device::new();
    in_a_call(&mut d).await;
    action(&mut d, ButtonEvent::Press).await;
    assert!(d.brain.snapshot().call_end.is_some());
    d.brain.call_pressed = None;
    let _live = in_a_group(&mut d);
    ring_from(&mut d, false).await.unwrap();
    let snapshot = d.brain.snapshot();
    assert!(snapshot.call.is_some());
    assert!(snapshot.call_end.is_none());
    assert!(d.brain.call_end.is_none());
}

// ChatGPT Dots (ADR 0050): which wake words and presses go to a call.

/// A satellite with ChatGPT Dots on and `wake_word` routed to it. Returns the commands
/// the Brain queues and the stop and mute controls: what it asks the connection task,
/// which doesn't run here.
fn with_dots(
    d: &mut Device,
    wake_word: &str,
) -> (
    Arc<crate::dots::Dots>,
    mpsc::Receiver<crate::dots::Command>,
    tokio::sync::watch::Receiver<crate::dots::Controls>,
) {
    use crate::dots::config::{Edit, TokenEdit};
    let dots = Arc::new(crate::dots::Dots::open(
        &d._dir.path().join("settings.toml"),
        0.0,
    ));
    dots.edit(Edit {
        revision: 0,
        enabled: true,
        url: "ws://127.0.0.1:8765/ws".into(),
        token: TokenEdit::Set(pinna_http::Secret::new("token")),
        wake_word: wake_word.into(),
        action_button: true,
        idle_timeout_s: 90,
        max_call_s: 1800,
        reconnect: true,
        reconnect_max_s: 30,
    })
    .unwrap();
    let commands = dots.take_receiver().unwrap();
    let controls = dots.subscribe_controls();
    d.brain.shared = Arc::new(Shared {
        dots: dots.clone(),
        ..Shared::default()
    });
    (dots, commands, controls)
}

fn in_dots_call(dots: &crate::dots::Dots, phase: pinna_dots::Phase) {
    dots.publish(crate::dots::Status {
        phase,
        ..crate::dots::Status::default()
    });
}

fn started(
    commands: &mut mpsc::Receiver<crate::dots::Command>,
) -> Option<pinna_dots::TriggerSource> {
    match commands.try_recv() {
        Ok(crate::dots::Command::Start { source, .. }) => Some(source),
        _ => None,
    }
}

async fn dashboard(d: &mut Device, make: fn(ApiReply) -> ApiCommand) -> Result<(), String> {
    let (tx, rx) = oneshot::channel();
    d.brain.handle(Input::Api(make(tx))).await;
    rx.await.unwrap().map(|_| ())
}

#[tokio::test]
async fn the_dots_wake_word_starts_a_call_and_no_home_assistant_request() {
    let mut d = Device::new();
    let (_dots, mut commands, _controls) = with_dots(&mut d, "alexa_v0.1");
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    assert_eq!(
        started(&mut commands),
        Some(pinna_dots::TriggerSource::WakeWord)
    );
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!d.brain.shared.streaming.load(Ordering::SeqCst));
    d.expect(&[]);
}

#[tokio::test]
async fn another_wake_word_goes_to_home_assistant_as_before() {
    let mut d = Device::new();
    let (_dots, mut commands, _controls) = with_dots(&mut d, "hey_dot");
    d.listen().await;
    assert!(commands.try_recv().is_err());
}

#[tokio::test]
async fn a_wake_word_during_a_dots_call_starts_nothing() {
    let mut d = Device::new();
    let (dots, mut commands, _controls) = with_dots(&mut d, "hey_dot");
    in_dots_call(&dots, pinna_dots::Phase::Speaking);
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.wake().await;
    assert!(commands.try_recv().is_err());
    assert_eq!(d.brain.phase, Phase::Idle);
    d.expect(&[]);
}

#[tokio::test]
async fn a_wake_word_right_after_a_dots_start_starts_no_request() {
    // The task hasn't reported the call yet: the claim alone keeps Home Assistant out.
    let mut d = Device::new();
    let (_dots, mut commands, _controls) = with_dots(&mut d, "");
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    assert_eq!(dashboard(&mut d, ApiCommand::StartDotsCall).await, Ok(()));
    assert!(started(&mut commands).is_some());
    d.wake().await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!d.brain.shared.streaming.load(Ordering::SeqCst));
    d.expect(&[]);
}

#[tokio::test]
async fn a_muted_satellite_starts_no_dots_call_from_any_trigger() {
    let mut d = Device::new();
    let (_dots, mut commands, controls) = with_dots(&mut d, "alexa_v0.1");
    d.brain.sw_muted = true;
    d.brain.apply_mute().await;
    assert!(controls.borrow().muted);
    d.wake().await;
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    let refused = dashboard(&mut d, ApiCommand::StartDotsCall).await;
    assert!(refused.unwrap_err().contains("microphones are off"));
    assert!(
        commands.try_recv().is_err(),
        "a muted satellite started a call"
    );
}

#[tokio::test]
async fn action_starts_a_dots_call_and_a_press_during_it_ends_it() {
    let mut d = Device::new();
    let (dots, mut commands, controls) = with_dots(&mut d, "");
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    assert_eq!(
        started(&mut commands),
        Some(pinna_dots::TriggerSource::Button)
    );
    in_dots_call(&dots, pinna_dots::Phase::Listening);
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    assert_eq!(controls.borrow().stops, 1);
    assert!(commands.try_recv().is_err());
    assert!(d.brain.local.run.is_none());
}

#[tokio::test]
async fn a_press_right_after_a_start_cancels_it() {
    // The start may still wait in the queue: the stop must reach the task anyway, and
    // the satellite is free again at once.
    let mut d = Device::new();
    let (_dots, mut commands, controls) = with_dots(&mut d, "");
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    let Ok(crate::dots::Command::Start { after_stops, .. }) = commands.try_recv() else {
        panic!("no start");
    };
    d.brain
        .handle(Input::Button(ButtonEvent::Press(Button::Action)))
        .await;
    assert!(
        controls.borrow().stops > after_stops,
        "the start isn't cancelled"
    );
    assert!(!d.brain.dots_busy());
}

#[tokio::test]
async fn the_dashboard_start_refuses_as_the_wake_word_does() {
    let mut d = Device::new();
    let (dots, mut commands, _controls) = with_dots(&mut d, "");
    // A ringing alarm.
    d.brain.ringing = Some(super::reminders::Ringing {
        id: "t".into(),
        since: Instant::now(),
        what: super::reminders::Ring::Timer,
    });
    let alarm = dashboard(&mut d, ApiCommand::StartDotsCall).await;
    assert!(alarm.unwrap_err().contains("alarm"));
    d.brain.ringing = None;
    // A call already open.
    in_dots_call(&dots, pinna_dots::Phase::Speaking);
    let open = dashboard(&mut d, ApiCommand::StartDotsCall).await;
    assert!(open.unwrap_err().contains("already open"));
    in_dots_call(&dots, pinna_dots::Phase::Idle);
    // A request in progress.
    d.brain.phase = Phase::Thinking(Instant::now());
    let request = dashboard(&mut d, ApiCommand::StartDotsCall).await;
    assert!(request.unwrap_err().contains("request"));
    assert!(commands.try_recv().is_err());
}

#[tokio::test]
async fn the_dashboard_cannot_start_a_request_during_a_dots_call() {
    let mut d = Device::new();
    let (dots, _commands, _controls) = with_dots(&mut d, "");
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    in_dots_call(&dots, pinna_dots::Phase::Listening);
    let refused = dashboard(&mut d, ApiCommand::StartConversation).await;
    assert!(refused.unwrap_err().contains("ChatGPT Dots"));
    assert_eq!(d.brain.phase, Phase::Idle);
}

#[tokio::test]
async fn a_timer_alarm_ends_the_dots_call() {
    let mut d = Device::new();
    let (dots, _commands, controls) = with_dots(&mut d, "");
    in_dots_call(&dots, pinna_dots::Phase::Speaking);
    d.brain.timer_finished("t".into()).await;
    assert_eq!(controls.borrow().stops, 1);
    assert!(d.brain.ringing.is_some());
}

#[tokio::test]
async fn the_dashboard_end_reaches_the_task_as_a_stop() {
    let mut d = Device::new();
    let (dots, _commands, controls) = with_dots(&mut d, "");
    in_dots_call(&dots, pinna_dots::Phase::Listening);
    assert_eq!(dashboard(&mut d, ApiCommand::EndDotsCall).await, Ok(()));
    assert_eq!(controls.borrow().stops, 1);
}

#[tokio::test]
async fn an_end_report_releases_the_start_claim() {
    let mut d = Device::new();
    let (_dots, _commands, _controls) = with_dots(&mut d, "");
    assert_eq!(dashboard(&mut d, ApiCommand::StartDotsCall).await, Ok(()));
    assert!(d.brain.dots_busy());
    d.brain
        .handle(Input::Dots(crate::dots::Note::StartDropped))
        .await;
    assert!(!d.brain.dots_busy());
}

#[tokio::test]
async fn the_ring_shows_the_dots_call() {
    let mut d = Device::new();
    let (dots, _commands, _controls) = with_dots(&mut d, "");
    d.brain.boot_done = true;
    for (phase, effect) in [
        (pinna_dots::Phase::Connecting, Effect::Thinking),
        (pinna_dots::Phase::Listening, Effect::Listening),
        (pinna_dots::Phase::Speaking, Effect::Speaking),
        (pinna_dots::Phase::Idle, Effect::Idle),
    ] {
        in_dots_call(&dots, phase);
        d.brain.refresh();
        assert_eq!(d.brain.leds.borrow().base, effect, "{phase:?}");
    }
    in_dots_call(&dots, pinna_dots::Phase::Listening);
    d.brain.sw_muted = true;
    d.brain.apply_mute().await;
    d.brain.refresh();
    assert_eq!(d.brain.leds.borrow().base, Effect::Muted);
}

#[tokio::test]
async fn a_failed_dots_call_shows_the_error() {
    let mut d = Device::new();
    let _ = with_dots(&mut d, "");
    d.brain
        .handle(Input::Dots(crate::dots::Note::Ended {
            reason: "link_lost".into(),
            failed: true,
        }))
        .await;
    assert_eq!(overlay(&d), Some(Effect::Error));
}
