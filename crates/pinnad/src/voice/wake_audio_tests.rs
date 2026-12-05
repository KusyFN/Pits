//! Home Assistant checks the wake word with the audio from before it (ADR 0049).

use bytes::Bytes;

use super::*;
use crate::mic::MicRouter;

struct Device {
    brain: Brain,
    events: mpsc::Receiver<DeviceEvent>,
    _dir: tempfile::TempDir,
}

impl Device {
    fn new() -> Self {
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
                reminders: None,
                settings: Settings::default(),
            },
        );
        Self {
            brain,
            events,
            _dir: dir,
        }
    }

    fn sent(&mut self) -> Vec<DeviceEvent> {
        let mut sent = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            sent.push(event);
        }
        sent
    }

    async fn ha(&mut self, cmd: HaCommand) {
        self.brain.handle(Input::Ha(cmd)).await;
    }

    async fn voice(&mut self, event: VoiceEventType) {
        self.ha(HaCommand::VoiceEvent {
            event,
            data: Vec::new(),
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

    /// Subscribed with the wake word audio, with 1.5 s of audio before a
    /// detection in the microphone's pre-roll.
    async fn checked_wake(&mut self) {
        self.ha(HaCommand::VoiceSubscribed(true)).await;
        self.ha(HaCommand::WakeWordAudio(true)).await;
        let mut router = MicRouter::default();
        for _ in 0..200 {
            router.route(
                Bytes::from(vec![0u8; 640]),
                false,
                &self.brain.shared.mic,
                None,
            );
        }
        router.mark_wake(&self.brain.shared.mic);
        self.wake().await;
    }

    fn chime_playing(&self) -> bool {
        matches!(self.brain.playback, Some((_, PlaybackKind::Cue, _)))
    }

    fn rejected(&self) -> u64 {
        self.brain
            .shared
            .counters
            .wakes_rejected
            .get_or_create(&crate::metrics::Word {
                word: "alexa_v0.1".into(),
            })
            .get()
    }
}

fn voice_start(sent: &[DeviceEvent]) -> Option<&Option<WakeWordAudio>> {
    sent.iter().find_map(|event| match event {
        DeviceEvent::VoiceStart {
            wake_word_audio, ..
        } => Some(wake_word_audio),
        _ => None,
    })
}

#[tokio::test]
async fn a_checked_wake_starts_with_its_audio_and_no_chime_yet() {
    let mut d = Device::new();
    d.brain.settings.wake_sound = Some(true);
    d.checked_wake().await;

    let sent = d.sent();
    let audio = voice_start(&sent)
        .expect("a run starts")
        .as_ref()
        .expect("the wake word audio is sent");
    assert_eq!(audio.id, "alexa_v0.1");
    assert_eq!(audio.bytes, 75 * 640);
    assert_eq!(audio.probability, 0.9);
    assert!(!d.chime_playing());
    assert!(matches!(d.brain.phase, Phase::Starting(_)));
}

#[tokio::test]
async fn a_rejected_wake_ends_quietly_and_counts() {
    let mut d = Device::new();
    d.checked_wake().await;
    d.sent();

    d.voice(VoiceEventType::WakeWordRejected).await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert_eq!(d.rejected(), 1);
    assert!(d.brain.playback.is_none());
    assert!(!d.sent().iter().any(|event| matches!(
        event,
        DeviceEvent::VoiceStop | DeviceEvent::VoiceFeatureFlags(_)
    )));

    // Home Assistant's RUN_END for the rejected run changes nothing.
    d.voice(VoiceEventType::RunEnd).await;
    assert_eq!(d.brain.phase, Phase::Idle);
    assert!(!d.brain.stale_run);
    assert!(!d.brain.run_ended);
    assert_eq!(d.rejected(), 1);
}

#[tokio::test]
async fn an_accepted_wake_plays_the_deferred_chime() {
    let mut d = Device::new();
    d.brain.settings.wake_sound = Some(true);
    d.checked_wake().await;
    assert!(!d.chime_playing());

    d.voice(VoiceEventType::WakeWordEnd).await;
    assert!(d.chime_playing());
    assert_eq!(d.rejected(), 0);
}

#[tokio::test]
async fn a_rejected_wake_never_plays_its_chime() {
    let mut d = Device::new();
    d.brain.settings.wake_sound = Some(true);
    d.checked_wake().await;

    d.voice(VoiceEventType::WakeWordRejected).await;
    d.voice(VoiceEventType::WakeWordEnd).await;
    assert!(!d.chime_playing());
}

#[tokio::test]
async fn without_the_check_the_run_has_no_audio_and_the_chime_plays_at_once() {
    let mut d = Device::new();
    d.brain.settings.wake_sound = Some(true);
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.ha(HaCommand::WakeWordAudio(false)).await;
    d.wake().await;

    assert_eq!(voice_start(&d.sent()), Some(&None));
    assert!(d.chime_playing());
}

#[tokio::test]
async fn the_check_is_only_for_home_assistant_mode() {
    let mut d = Device::new();
    d.ha(HaCommand::VoiceSubscribed(true)).await;
    d.ha(HaCommand::WakeWordAudio(true)).await;
    assert!(d.brain.shared.mic.wake_audio());

    d.brain.settings.mode = Mode::Standalone;
    d.ha(HaCommand::WakeWordAudio(true)).await;
    assert!(!d.brain.shared.mic.wake_audio());
}
