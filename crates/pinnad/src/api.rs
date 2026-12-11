//! Local control API: ConnectRPC `pinna.v1.DeviceService`, served over plain HTTP.
//!
//! No authentication here — bind it to loopback only. On the dashboard listener
//! `auth::layer` checks a session in front of it once the owner sets a password
//! (ADR 0029). The service holds no state of its own beyond that: reads come
//! from the brain's status `watch`, commands go to the brain as inputs and are
//! answered with the state right after they were applied.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::settings::Gesture;

use anyhow::{Context, Result};
use buffa::MessageField;
use connectrpc::{ConnectError, RequestContext, Response, Router, Server, ServiceRequest};
use connectrpc::{ServiceResult, ServiceStream};
use futures::{Stream, StreamExt};
use pinna_api::{AddWakeWordRequest, AddWakeWordResponse};
use pinna_api::{
    AllowGroupJoinRequest, AllowGroupJoinResponse, HangUpRequest, HangUpResponse,
    OpenHomeAssistantWindowRequest, OpenHomeAssistantWindowResponse,
};
use pinna_api::{
    Calibration, CalibrationEvent, CalibrationEventKind, ClearNotificationRequest,
    ClearNotificationResponse, DeviceService, GetNetworkRequest, GetNetworkResponse,
    GetStatusRequest, GetStatusResponse, GetUpdatesRequest, GetUpdatesResponse,
    InstallUpdateRequest, InstallUpdateResponse, LastBoot as LastBootMsg, LastBootOutcome,
    LedTestRequest, LedTestResponse, ListLogsRequest, ListLogsResponse, RebootRequest,
    RebootResponse, SetActiveSlotRequest, SetActiveSlotResponse, SetMuteRequest, SetMuteResponse,
    SetStreamMetadataRequest, SetStreamMetadataResponse, SetStreamVolumeRequest,
    SetStreamVolumeResponse, SetVolumeRequest, SetVolumeResponse, StartCalibrationRequest,
    StartCalibrationResponse, StartConversationRequest, StartConversationResponse, Status,
    StopCalibrationRequest, StopCalibrationResponse, StopConversationRequest,
    StopConversationResponse, Timer, UpdateSettingsRequest, UpdateSettingsResponse, WakeEvent,
    WakeWord, WakeWordOption, WatchInstallRequest, WatchInstallResponse, WatchLogsRequest,
    WatchLogsResponse, WatchRingRequest, WatchRingResponse, WatchStatusRequest,
    WatchStatusResponse,
};
use pinna_api::{
    CancelConfirmationRequest, CancelConfirmationResponse, ConfirmationState, CreateTokenRequest,
    CreateTokenResponse, GetSecurityRequest, GetSecurityResponse, LeaveDashboardOpenRequest,
    LeaveDashboardOpenResponse, RecordAudioRequest, RecordAudioResponse,
    RemoveDashboardPasswordRequest, RemoveDashboardPasswordResponse, SetDashboardPasswordRequest,
    SetDashboardPasswordResponse, SignOutEverywhereRequest, SignOutEverywhereResponse,
    StartConfirmationRequest, StartConfirmationResponse, StopRecordingRequest,
    StopRecordingResponse, WatchConfirmationRequest, WatchConfirmationResponse,
};
use pinna_api::{CheckForUpdatesRequest, CheckForUpdatesResponse};
use pinna_api::{
    ControlMediaRequest, ControlMediaResponse, Media, MediaCommand, MediaState, PlayMediaRequest,
    PlayMediaResponse, RingLight, SetRingLightRequest, SetRingLightResponse,
};
use pinna_api::{
    FactoryResetRequest, FactoryResetResponse, ForgetWifiRequest, ForgetWifiResponse,
    JoinWifiRequest, JoinWifiResponse, KeepWifiRequest, KeepWifiResponse, ListSatellitesRequest,
    ListSatellitesResponse, ListTimeZonesRequest, ListTimeZonesResponse, ListWifiRequest,
    ListWifiResponse, ScanWifiRequest, ScanWifiResponse,
};
use pinna_api::{
    ForgetBluetoothDeviceRequest, ForgetBluetoothDeviceResponse, ReportBluetoothRequest,
    ReportBluetoothResponse, StartBluetoothPairingRequest, StartBluetoothPairingResponse,
    StopBluetoothPairingRequest, StopBluetoothPairingResponse,
};
use pinna_api::{RemoveWakeWordRequest, RemoveWakeWordResponse};
use pinna_api::{
    StartDebuggingRequest, StartDebuggingResponse, StopDebuggingRequest, StopDebuggingResponse,
    WatchTimelineRequest, WatchTimelineResponse,
};
use pinna_hal::led::{Frame, RING_PIXELS, Rgb};
use tokio::sync::{mpsc, oneshot, watch};

use crate::auth::{Auth, ConfirmProgress, Purpose, TokenKind, layer::Session};
use crate::boot;
use crate::group::Group;
use crate::leds::LightEffect;
use crate::reminders::Reminders;
#[cfg(test)]
use crate::updates::UpdaterPaths;
use crate::updates::auto::{InstallMode, Window, format_time, parse_time};
use crate::updates::{Event, Origin, Source, UpdateChannel, Updater, stage_of};
use crate::voice::{
    ApiCommand, ApiReply, Input, RecordingKind, RingLightPatch, SettingsPatch, Snapshot,
};
use crate::wakewords::{Checker, MAX_MODEL_BYTES, Refusal};
use crate::wifi::{Wifi, WifiPaths};
use crate::{logs, network, satellites, wifi};

/// What does not change while pinnad runs.
#[derive(Debug, Clone)]
pub struct Info {
    /// The running image version (pinna-init's boot-version), or pinnad's own
    /// version where no image was booted.
    pub version: String,
    pub mac: String,
    /// The IANA zones on offer (ADR 0007).
    pub time_zones: Arc<Vec<String>>,
    pub audio_backend: String,
    pub led_backend: String,
    pub model: String,
    /// The development VM's virtual Echo Dot (ADR 0014).
    pub virtual_device: bool,
    /// How the boot before this one ended (pstore, ADR 0012).
    pub last_boot: boot::LastBoot,
    /// The image carries the ESPHome key, so a factory reset keeps it.
    pub key_from_image: bool,
}

pub struct DeviceApi {
    info: Info,
    started: Instant,
    status: watch::Receiver<Snapshot>,
    /// The frames the ring shows (leds::run).
    ring: watch::Receiver<Frame>,
    inputs: mpsc::Sender<Input>,
    updater: Arc<Updater>,
    wifi: Arc<Wifi>,
    /// What the background search last found (satellites::run).
    satellites: watch::Receiver<satellites::Seen>,
    /// Tests the models owners upload (ADR 0013).
    wake_checker: Arc<Checker>,
    /// Whether the satellite has the setup hotspot, and how it does
    /// (ADR 0028).
    has_hotspot: bool,
    hotspot: watch::Receiver<crate::hotspot::State>,
    /// The dashboard password, tokens and confirmation (ADR 0029).
    auth: Option<Arc<Auth>>,
    /// Whose satellites in the list are members (ADR 0029).
    group: Option<Arc<Group>>,
    /// Records the microphones (ADR 0030).
    recorder: Option<Arc<crate::recording::Recorder>>,
    /// The debugging timeline (ADR 0036).
    timeline: Option<Arc<crate::timeline::Timeline>>,
    /// The reminders and alarms, for the missed count and the next one in
    /// Status (ADR 0047).
    reminders: Option<Arc<Reminders>>,
    /// ChatGPT Dots, served beside this service (ADR 0050).
    dots: Option<Arc<crate::dots::api::DotsApi>>,
}

/// WatchRing sends at most one frame per this interval.
const RING_INTERVAL: std::time::Duration = std::time::Duration::from_millis(40);

impl DeviceApi {
    #[cfg(test)]
    pub fn new(info: Info, status: watch::Receiver<Snapshot>, inputs: mpsc::Sender<Input>) -> Self {
        Self::with_updater(info, status, inputs, Updater::new(UpdaterPaths::default()))
    }

    pub fn with_updater(
        info: Info,
        status: watch::Receiver<Snapshot>,
        inputs: mpsc::Sender<Input>,
        updater: impl Into<Arc<Updater>>,
    ) -> Self {
        Self {
            info,
            started: Instant::now(),
            status,
            ring: watch::channel([Rgb::OFF; RING_PIXELS]).1,
            inputs,
            updater: updater.into(),
            wifi: Arc::new(Wifi::new(WifiPaths::default())),
            satellites: watch::channel(satellites::Seen::default()).1,
            wake_checker: Arc::new(Checker::disabled()),
            has_hotspot: false,
            hotspot: watch::channel(crate::hotspot::State::default()).1,
            auth: None,
            group: None,
            recorder: None,
            timeline: None,
            reminders: None,
            dots: None,
        }
    }

    /// Show the missed reminders and the next one in Status (ADR 0047).
    /// Serve `DotsService` on the dashboard's listener (ADR 0050).
    pub fn with_dots(mut self, dots: Arc<crate::dots::Dots>) -> Self {
        self.dots = Some(Arc::new(crate::dots::api::DotsApi::new(
            dots,
            self.inputs.clone(),
        )));
        self
    }

    pub fn dots_api(&self) -> Option<Arc<crate::dots::api::DotsApi>> {
        self.dots.clone()
    }

    pub fn with_reminders(mut self, reminders: Arc<Reminders>) -> Self {
        self.reminders = Some(reminders);
        self
    }

    /// Answer `RecordAudio` and `StopRecording` with `recorder`.
    pub fn with_recorder(mut self, recorder: Arc<crate::recording::Recorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Answer `StartDebugging`, `StopDebugging` and `WatchTimeline` with
    /// `timeline`.
    pub fn with_timeline(mut self, timeline: Arc<crate::timeline::Timeline>) -> Self {
        self.timeline = Some(timeline);
        self
    }

    fn timeline(&self) -> Result<&Arc<crate::timeline::Timeline>, ConnectError> {
        self.timeline
            .as_ref()
            .ok_or_else(|| ConnectError::unavailable("This satellite can't debug."))
    }

    pub fn with_hotspot(
        mut self,
        has: bool,
        hotspot: watch::Receiver<crate::hotspot::State>,
    ) -> Self {
        self.has_hotspot = has;
        self.hotspot = hotspot;
        self
    }

    /// The Wi-Fi the dashboard drives, for the setup hotspot (ADR 0028).
    pub fn wifi(&self) -> Arc<Wifi> {
        self.wifi.clone()
    }

    /// Mark the satellites in the list that are members of this satellite's
    /// group, which their key confirms (ADR 0029).
    pub fn with_group(mut self, group: Arc<Group>) -> Self {
        self.group = Some(group);
        self
    }

    /// Answer the calls about the dashboard password with `auth`.
    pub fn with_auth(mut self, auth: Arc<Auth>) -> Self {
        self.auth = Some(auth);
        self
    }

    fn auth(&self) -> Result<&Arc<Auth>, ConnectError> {
        self.auth
            .as_ref()
            .ok_or_else(|| ConnectError::unavailable("This satellite has no dashboard security."))
    }

    /// Test uploaded wake word models with `checker`.
    pub fn with_wake_checker(mut self, checker: Checker) -> Self {
        self.wake_checker = Arc::new(checker);
        self
    }

    /// A request reached the dashboard at this local address (ADR 0008: a
    /// network on trial is kept once someone reaches it there).
    pub fn reached(&self, local: IpAddr) {
        self.wifi.reached(local);
    }

    /// Undo a Wi-Fi trial that a stopped pinnad left behind.
    pub async fn recover_wifi(&self) {
        self.wifi.recover().await;
    }

    /// Stream the frames on `ring` to WatchRing.
    pub fn with_ring(mut self, ring: watch::Receiver<Frame>) -> Self {
        self.ring = ring;
        self
    }

    pub fn with_satellites(mut self, satellites: watch::Receiver<satellites::Seen>) -> Self {
        self.satellites = satellites;
        self
    }

    /// Talk to another wpa_supplicant (tests).
    #[cfg(test)]
    pub fn with_wifi(mut self, wifi: Wifi) -> Self {
        self.wifi = Arc::new(wifi);
        self
    }

    fn render(&self, s: &Snapshot) -> Status {
        render(&self.info, self.started, s, self.reminders.as_deref())
    }

    /// The latest state, as it changes.
    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn watch(&self) -> watch::Receiver<Snapshot> {
        self.status.clone()
    }

    async fn command(
        &self,
        make: impl FnOnce(ApiReply) -> ApiCommand,
    ) -> Result<Snapshot, ConnectError> {
        let (tx, rx) = oneshot::channel();
        self.inputs
            .send(Input::Api(make(tx)))
            .await
            .map_err(|_| ConnectError::unavailable("pinnad is shutting down"))?;
        rx.await
            .map_err(|_| ConnectError::unavailable("pinnad is shutting down"))?
            .map_err(ConnectError::failed_precondition)
    }
}

pub(crate) fn api_mode(mode: crate::settings::Mode) -> pinna_api::Mode {
    match mode {
        crate::settings::Mode::HomeAssistant => pinna_api::Mode::MODE_HOME_ASSISTANT,
        crate::settings::Mode::Standalone => pinna_api::Mode::MODE_STANDALONE,
    }
}

fn render(info: &Info, started: Instant, s: &Snapshot, reminders: Option<&Reminders>) -> Status {
    let now = Instant::now();
    // Reminders ring only in standalone mode (ADR 0047): in Home Assistant
    // mode the Overview shows neither the missed nor the next one.
    let reminders = reminders.filter(|_| s.mode == crate::settings::Mode::Standalone);
    let (zone, _) = crate::clock::resolve(s.settings.time_zone.as_deref());
    let next = reminders.and_then(|r| r.next_due(jiff::Timestamp::now(), &zone));
    Status {
        version: info.version.clone(),
        name: s.name.clone(),
        mac: info.mac.clone(),
        model: info.model.clone(),
        uptime_seconds: started.elapsed().as_secs(),
        phase: s.phase.into(),
        mode: api_mode(s.mode).into(),
        muted: s.hw_muted || s.sw_muted,
        hardware_muted: s.hw_muted,
        software_muted: s.sw_muted,
        volume: s.volume.into(),
        ha_connected: s.ha_connected,
        voice_subscribed: s.voice_subscribed,
        wake_word: MessageField::some(WakeWord {
            phrase: s.wake_words.phrases(&s.active_wake_words),
            enabled: s.wake_enabled,
            threshold: s.settings.wake_threshold(),
            recent: s
                .recent_wakes
                .iter()
                .map(|w| WakeEvent {
                    unix_ms: w.unix_ms,
                    woke: w.woke,
                    score: w.score,
                    wakes_from: pinna_wakeword::WakeConfig::min_sensitivity_for(w.score)
                        .map(u32::from),
                    reached_threshold: w.reached_threshold,
                    phrase: w.phrase.clone(),
                    ..Default::default()
                })
                .collect(),
            calibration: s.calibration.as_ref().map_or_else(MessageField::none, |c| {
                MessageField::some(Calibration {
                    started_from: c.started_from.into(),
                    events: c
                        .events
                        .iter()
                        .map(|e| CalibrationEvent {
                            id: e.id,
                            kind: calibration_kind(e.kind).into(),
                            raise: e.raise,
                            score: e.score,
                            from: e.from.into(),
                            to: e.to.into(),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                })
            }),
            available: s
                .wake_words
                .words()
                .iter()
                .map(|w| WakeWordOption {
                    id: w.id.clone(),
                    phrase: w.phrase.clone(),
                    custom: w.custom,
                    error: w.error.clone().unwrap_or_default(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        timers: s
            .timers
            .iter()
            .map(|t| Timer {
                id: t.id.clone(),
                name: t.name.clone(),
                seconds_left: if t.active {
                    let elapsed = now.saturating_duration_since(t.at).as_secs() as u32;
                    t.left.saturating_sub(elapsed)
                } else {
                    t.left
                },
                total_seconds: t.total,
                active: t.active,
                ..Default::default()
            })
            .collect(),
        audio_backend: info.audio_backend.clone(),
        led_backend: info.led_backend.clone(),
        alarm_ringing: s.alarm_ringing,
        notification: s.settings.notification,
        virtual_device: info.virtual_device,
        last_boot: MessageField::some(last_boot(&info.last_boot)),
        airplay: MessageField::some(airplay(&s.airplay)),
        bluetooth: MessageField::some(bluetooth(&s.bluetooth)),
        sendspin: MessageField::some(sendspin(&s.sendspin)),
        settings: MessageField::some(pinna_api::Settings {
            wake_word: s.settings.wake_word,
            wake_sensitivity: s.settings.wake_sensitivity.into(),
            led_brightness: s.settings.led_brightness.into(),
            wake_words: s.active_wake_words.clone(),
            friendly_name: s.friendly_name.clone(),
            default_name: s.default_name,
            wake_sound: s.wake_sound,
            url: s.settings.url.clone().unwrap_or_default(),
            airplay: s.settings.airplay,
            bluetooth: s.settings.bluetooth,
            sendspin: s.settings.sendspin,
            time_zone: s.settings.time_zone.clone().unwrap_or_else(|| "UTC".into()),
            reply_volume: s.settings.reply_volume.map(u32::from),
            listening_direction: s.settings.listening_direction,
            update_channel: proto_channel(s.update_channel).into(),
            mode: api_mode(s.settings.mode).into(),
            group_messages: s.settings.group_messages(),
            calls: s.settings.calls(),
            install_updates: proto_install_updates(s.settings.install_updates()).into(),
            install_window_start: format_time(s.settings.install_window().start()),
            install_window_end: format_time(s.settings.install_window().end()),
            include_in_statistics: s.settings.include_in_statistics(),
            wake_sound_tone: proto_wake_sound_tone(s.settings.wake_sound_tone()).into(),
            timer_alarm_sound: proto_timer_alarm_sound(s.settings.timer_alarm_sound()).into(),
            action_press: MessageField::some(proto_gesture(s, Gesture::Press)),
            action_double_press: MessageField::some(proto_gesture(s, Gesture::DoublePress)),
            action_hold: MessageField::some(proto_gesture(s, Gesture::Hold)),
            baby_monitor_sensitivity: proto_baby_monitor_sensitivity(
                s.settings.baby_monitor_sensitivity(),
            )
            .into(),
            ..Default::default()
        }),
        api_encrypted: s.encrypted,
        api_key_from_image: info.key_from_image,
        led_test: s.led_test,
        ring_light: MessageField::some(ring_light(&s.ring_light)),
        media: MessageField::some(media(&s.media)),
        assistant: MessageField::some(assistant(&s.assist)),
        held_messages: s.held_messages,
        answered_by: s.answered_by.clone(),
        missed_reminders: reminders.map_or(0, |r| r.missed_count() as u32),
        next_reminder: next.map_or_else(MessageField::none, |(at, r)| {
            MessageField::some(pinna_api::NextReminder {
                id: r.id.clone(),
                at_unix_ms: u64::try_from(at.as_millisecond()).unwrap_or(0),
                alarm: r.is_alarm(),
                ..Default::default()
            })
        }),
        debugging: s.debugging.map_or_else(MessageField::none, |d| {
            let left =
                |until: Instant| until.saturating_duration_since(now).as_secs_f32().ceil() as u32;
            MessageField::some(pinna_api::Debugging {
                seconds_left: left(d.until),
                levels_seconds_left: d.levels_until.map_or(0, left),
                text_seconds_left: d.text_until.map_or(0, left),
                ..Default::default()
            })
        }),
        baby_monitor: MessageField::some(crate::monitor::render(&s.baby_monitor)),
        call: match (&s.call, &s.call_end) {
            (Some(v), _) => MessageField::some(call_view(v, now)),
            (None, Some(e)) => MessageField::some(call_end_view(e, now)),
            (None, None) => MessageField::none(),
        },
        recording: s.recording.map_or_else(MessageField::none, |r| {
            MessageField::some(pinna_api::Recording {
                seconds_left: r.until.saturating_duration_since(now).as_secs_f32().ceil() as u32,
                from: r.from.to_string(),
                kind: match r.kind {
                    RecordingKind::Audio => pinna_api::RecordingKind::RECORDING_KIND_AUDIO,
                    RecordingKind::Enrollment => {
                        pinna_api::RecordingKind::RECORDING_KIND_ENROLLMENT
                    }
                }
                .into(),
                ..Default::default()
            })
        }),
        ..Default::default()
    }
}

/// Standalone mode's readiness.
fn assistant(a: &crate::voice::AssistStatus) -> pinna_api::AssistantStatus {
    pinna_api::AssistantStatus {
        ready: a.ready,
        stt_ready: a.slots.stt,
        brain_ready: a.slots.chat,
        tts_ready: a.slots.tts,
        label: a.label.clone(),
        last_error: a
            .last_error
            .as_ref()
            .map(|f| pinna_assist::check::request_failure(&f.error))
            .unwrap_or_default(),
        last_error_slot: a
            .last_error
            .as_ref()
            .map(|f| f.error.slot.label().into())
            .unwrap_or_default(),
        last_error_preset: a
            .last_error
            .as_ref()
            .map(|f| f.error.preset.label().into())
            .unwrap_or_default(),
        last_error_unix_ms: a
            .last_error
            .as_ref()
            .and_then(|f| f.at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64),
        ..Default::default()
    }
}

fn proto_install_updates(m: InstallMode) -> pinna_api::InstallUpdates {
    match m {
        InstallMode::Manually => pinna_api::InstallUpdates::INSTALL_UPDATES_MANUALLY,
        InstallMode::Automatically => pinna_api::InstallUpdates::INSTALL_UPDATES_AUTOMATICALLY,
    }
}

fn proto_wake_sound_tone(t: crate::settings::WakeSoundTone) -> pinna_api::WakeSoundTone {
    use crate::settings::WakeSoundTone as Tone;
    match t {
        Tone::Soft => pinna_api::WakeSoundTone::WAKE_SOUND_TONE_SOFT,
        Tone::Low => pinna_api::WakeSoundTone::WAKE_SOUND_TONE_LOW,
        Tone::Classic => pinna_api::WakeSoundTone::WAKE_SOUND_TONE_CLASSIC,
    }
}

fn proto_timer_alarm_sound(s: crate::settings::TimerAlarmSound) -> pinna_api::TimerAlarmSound {
    use crate::settings::TimerAlarmSound as Sound;
    match s {
        Sound::Beeps => pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BEEPS,
        Sound::Chimes => pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_CHIMES,
        Sound::Bell => pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BELL,
    }
}

fn proto_gesture(s: &Snapshot, gesture: Gesture) -> pinna_api::ActionGesture {
    use crate::settings::ButtonAction as A;
    use pinna_api::ButtonAction as P;
    let settings = &s.settings;
    let action = match settings.action(gesture, s.in_group) {
        A::Nothing => P::BUTTON_ACTION_NOTHING,
        A::Request => P::BUTTON_ACTION_REQUEST,
        A::PlayPause => P::BUTTON_ACTION_PLAY_PAUSE,
        A::Mute => P::BUTTON_ACTION_MUTE,
        A::SwitchMode => P::BUTTON_ACTION_SWITCH_MODE,
        A::Prompt => P::BUTTON_ACTION_PROMPT,
        A::BabyMonitor => P::BUTTON_ACTION_BABY_MONITOR,
    };
    pinna_api::ActionGesture {
        action: action.into(),
        prompt: settings.prompt(gesture).to_owned(),
        ..Default::default()
    }
}

/// A gesture of the Action button from `UpdateSettings`, checked (ADR 0048).
fn gesture_change(
    gesture: Gesture,
    action: Option<pinna_api::ButtonAction>,
    prompt: &str,
) -> Result<(Gesture, crate::settings::ButtonAction, Option<String>), ConnectError> {
    use crate::settings::ButtonAction as A;
    use pinna_api::ButtonAction as P;
    let action = match action {
        Some(P::BUTTON_ACTION_NOTHING) => A::Nothing,
        Some(P::BUTTON_ACTION_REQUEST) => A::Request,
        Some(P::BUTTON_ACTION_PLAY_PAUSE) => A::PlayPause,
        Some(P::BUTTON_ACTION_MUTE) => A::Mute,
        Some(P::BUTTON_ACTION_SWITCH_MODE) => A::SwitchMode,
        Some(P::BUTTON_ACTION_PROMPT) => A::Prompt,
        Some(P::BUTTON_ACTION_BABY_MONITOR) => A::BabyMonitor,
        _ => {
            return Err(ConnectError::invalid_argument(format!(
                "Choose an action for {}.",
                gesture.name()
            )));
        }
    };
    if !action.allowed(gesture) {
        return Err(ConnectError::invalid_argument(match action {
            A::SwitchMode => "Only Hold can switch the mode.",
            _ => "Only Hold can turn the baby monitor on and off.",
        }));
    }
    let prompt = if prompt.trim().is_empty() {
        None
    } else {
        Some(crate::checks::question(prompt).map_err(ConnectError::invalid_argument)?)
    };
    Ok((gesture, action, prompt))
}

fn proto_baby_monitor_sensitivity(
    s: crate::monitor::noise::Sensitivity,
) -> pinna_api::BabyMonitorSensitivity {
    use crate::monitor::noise::Sensitivity;
    use pinna_api::BabyMonitorSensitivity as Proto;
    match s {
        Sensitivity::Low => Proto::BABY_MONITOR_SENSITIVITY_LOW,
        Sensitivity::Medium => Proto::BABY_MONITOR_SENSITIVITY_MEDIUM,
        Sensitivity::High => Proto::BABY_MONITOR_SENSITIVITY_HIGH,
    }
}

fn proto_channel(c: UpdateChannel) -> pinna_api::UpdateChannel {
    match c {
        UpdateChannel::Stable => pinna_api::UpdateChannel::UPDATE_CHANNEL_STABLE,
        UpdateChannel::Beta => pinna_api::UpdateChannel::UPDATE_CHANNEL_BETA,
        UpdateChannel::Off => pinna_api::UpdateChannel::UPDATE_CHANNEL_OFF,
    }
}

/// The media player as the API reports it.
fn media(m: &crate::voice::MediaSnapshot) -> Media {
    use pinna_esphome::MediaPlayerStateKind as K;
    let state = match m.state {
        K::Idle => MediaState::MEDIA_STATE_IDLE,
        K::Playing => MediaState::MEDIA_STATE_PLAYING,
        K::Paused => MediaState::MEDIA_STATE_PAUSED,
        K::Announcing => MediaState::MEDIA_STATE_ANNOUNCING,
    };
    Media {
        state: buffa::EnumValue::Known(state),
        url: m.url.clone().unwrap_or_default(),
        stream: m.stream,
        muted: m.muted,
        error: m.error.clone().unwrap_or_default(),
        error_url: m.error_url.clone().unwrap_or_default(),
        available: m.available,
        volume: m.volume.into(),
        title: m.track.title.clone(),
        artist: m.track.artist.clone(),
        album: m.track.album.clone(),
        station: m.track.station.clone(),
        source: m.source.clone(),
        ..Default::default()
    }
}

/// The ring light as the API reports it.
fn ring_light(l: &crate::voice::RingLight) -> RingLight {
    let byte = |v: f32| u32::from((v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (r, g, b) = l.rgb;
    RingLight {
        on: l.on,
        brightness: (l.brightness.clamp(0.0, 1.0) * 100.0).round() as u32,
        rgb: byte(r) << 16 | byte(g) << 8 | byte(b),
        effect: l.effect.name().into(),
        effects: LightEffect::NAMES.iter().map(|&n| n.into()).collect(),
        ..Default::default()
    }
}

/// The proto kind of a calibration event.
fn calibration_kind(kind: crate::calibration::EventKind) -> CalibrationEventKind {
    use crate::calibration::{EventKind, Unchanged};
    match kind {
        EventKind::Woke => CalibrationEventKind::CALIBRATION_EVENT_KIND_WOKE,
        EventKind::Raised => CalibrationEventKind::CALIBRATION_EVENT_KIND_RAISED,
        EventKind::Lowered => CalibrationEventKind::CALIBRATION_EVENT_KIND_LOWERED,
        EventKind::Unchanged(Unchanged::NothingHeard) => {
            CalibrationEventKind::CALIBRATION_EVENT_KIND_NOTHING_HEARD
        }
        EventKind::Unchanged(Unchanged::NoSettingHelps) => {
            CalibrationEventKind::CALIBRATION_EVENT_KIND_NO_SETTING_HELPS
        }
        EventKind::Unchanged(Unchanged::WouldUndo) => {
            CalibrationEventKind::CALIBRATION_EVENT_KIND_WOULD_UNDO
        }
    }
}

/// A satellite found on the network, as the API reports it.
pub(crate) fn satellite(f: satellites::Found) -> pinna_api::Satellite {
    pinna_api::Satellite {
        name: f.name,
        host: f.host,
        friendly_name: f.friendly_name,
        board: f.board,
        mac: f.mac,
        version: f.version,
        web_port: f.web_port.into(),
        url: f.url,
        ipv4: f.ipv4.iter().map(ToString::to_string).collect(),
        ipv6: f.ipv6.iter().map(ToString::to_string).collect(),
        ..Default::default()
    }
}

/// The previous boot's verdict, as the API reports it.
fn airplay(r: &crate::airplay::Report) -> pinna_api::AirPlay {
    use crate::airplay::State;
    use pinna_api::AirPlayState as S;
    let (state, reason) = match &r.state {
        State::Off => (S::AIRPLAY_STATE_OFF, ""),
        State::Starting => (S::AIRPLAY_STATE_STARTING, ""),
        State::Ready => (S::AIRPLAY_STATE_READY, ""),
        State::Failed(why) => (S::AIRPLAY_STATE_FAILED, why.as_str()),
        State::Unavailable => (S::AIRPLAY_STATE_UNAVAILABLE, ""),
    };
    pinna_api::AirPlay {
        state: buffa::EnumValue::Known(state),
        name: r.name.clone(),
        reason: reason.into(),
        ..Default::default()
    }
}

/// Bluetooth as the API reports it.
fn bluetooth(r: &crate::bluetooth::Report) -> pinna_api::Bluetooth {
    use crate::airplay::State;
    use pinna_api::BluetoothState as S;
    let (state, reason) = match &r.state {
        State::Off => (S::BLUETOOTH_STATE_OFF, ""),
        State::Starting => (S::BLUETOOTH_STATE_STARTING, ""),
        State::Ready => (S::BLUETOOTH_STATE_READY, ""),
        State::Failed(why) => (S::BLUETOOTH_STATE_FAILED, why.as_str()),
        State::Unavailable => (S::BLUETOOTH_STATE_UNAVAILABLE, ""),
    };
    pinna_api::Bluetooth {
        state: buffa::EnumValue::Known(state),
        name: r.name.clone(),
        address: r.address.clone(),
        pairing_until_ms: r.pairing_until_ms,
        pairing_seconds_left: r.pairing_until.map_or(0, |u| {
            u.saturating_duration_since(std::time::Instant::now())
                .as_secs_f64()
                .ceil() as u32
        }),
        devices: r
            .devices
            .iter()
            .map(|d| pinna_api::BluetoothDevice {
                address: d.address.clone(),
                name: d.name.clone(),
                connected: d.connected,
                ..Default::default()
            })
            .collect(),
        reason: reason.into(),
        ..Default::default()
    }
}

/// The Sendspin player as the API reports it (ADR 0027).
fn sendspin(r: &crate::sendspin::Report) -> pinna_api::Sendspin {
    use crate::sendspin::State;
    use pinna_api::SendspinState as S;
    let state = match &r.state {
        State::Off => S::SENDSPIN_STATE_OFF,
        State::Ready => S::SENDSPIN_STATE_READY,
        State::Connected(_) => S::SENDSPIN_STATE_CONNECTED,
        State::Playing => S::SENDSPIN_STATE_PLAYING,
        State::Failed(_) => S::SENDSPIN_STATE_FAILED,
        State::Unavailable => S::SENDSPIN_STATE_UNAVAILABLE,
    };
    pinna_api::Sendspin {
        state: buffa::EnumValue::Known(state),
        name: r.name.clone(),
        server: r.server.clone(),
        reason: r.reason.clone(),
        exact_timing: r.exact_timing,
        ..Default::default()
    }
}

fn last_boot(lb: &boot::LastBoot) -> LastBootMsg {
    let outcome = match lb.outcome {
        boot::Outcome::Cold => LastBootOutcome::LAST_BOOT_OUTCOME_COLD_START,
        boot::Outcome::Clean => LastBootOutcome::LAST_BOOT_OUTCOME_RESTARTED,
        boot::Outcome::Rescue => LastBootOutcome::LAST_BOOT_OUTCOME_RESCUE,
        boot::Outcome::Crashed => LastBootOutcome::LAST_BOOT_OUTCOME_CRASHED,
        boot::Outcome::Reset => LastBootOutcome::LAST_BOOT_OUTCOME_RESET,
    };
    LastBootMsg {
        outcome: buffa::EnumValue::Known(outcome),
        reason: lb.reason.clone().unwrap_or_default(),
        summary: lb.summary(),
        ..Default::default()
    }
}

/// A request from the device itself (a bridge on loopback), not the network.
fn from_device(peer: Option<SocketAddr>) -> bool {
    peer.is_some_and(|a| a.ip().to_canonical().is_loopback())
}

#[allow(refining_impl_trait)]
impl DeviceService for DeviceApi {
    async fn get_status(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetStatusRequest>,
    ) -> ServiceResult<GetStatusResponse> {
        let status = self.render(&self.status.borrow());
        Response::ok(GetStatusResponse {
            status: MessageField::some(status),
            ..Default::default()
        })
    }

    async fn set_volume(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SetVolumeRequest>,
    ) -> ServiceResult<SetVolumeResponse> {
        let percent = crate::checks::percent("percent", request.percent)
            .map_err(ConnectError::invalid_argument)?;
        let snap = self.command(|r| ApiCommand::SetVolume(percent, r)).await?;
        Response::ok(SetVolumeResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn set_stream_volume(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, SetStreamVolumeRequest>,
    ) -> ServiceResult<SetStreamVolumeResponse> {
        if !from_device(ctx.peer_addr()) {
            return Err(ConnectError::permission_denied(
                "only the device's own bridges set the stream volume",
            ));
        }
        let percent = crate::checks::percent("percent", request.percent)
            .map_err(ConnectError::invalid_argument)?;
        let snap = self
            .command(|r| ApiCommand::SetStreamVolume(percent, r))
            .await?;
        Response::ok(SetStreamVolumeResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn set_stream_metadata(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, SetStreamMetadataRequest>,
    ) -> ServiceResult<SetStreamMetadataResponse> {
        if !from_device(ctx.peer_addr()) {
            return Err(ConnectError::permission_denied(
                "only the device's own bridges set the stream metadata",
            ));
        }
        let source = request.source.to_owned();
        if !pinna_audio::media::is_source_name(&source) {
            return Err(ConnectError::invalid_argument(format!(
                "source must be 1 to {} of a-z, 0-9 and -",
                pinna_audio::media::SOURCE_MAX
            )));
        }
        let track = pinna_audio::Track {
            title: request.title.to_owned(),
            artist: request.artist.to_owned(),
            album: request.album.to_owned(),
            station: String::new(),
        };
        let snap = self
            .command(|r| ApiCommand::SetStreamMetadata(source, track, r))
            .await?;
        Response::ok(SetStreamMetadataResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn set_mute(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SetMuteRequest>,
    ) -> ServiceResult<SetMuteResponse> {
        let muted = request.muted;
        let snap = self.command(|r| ApiCommand::SetMute(muted, r)).await?;
        Response::ok(SetMuteResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn start_conversation(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StartConversationRequest>,
    ) -> ServiceResult<StartConversationResponse> {
        let snap = self.command(ApiCommand::StartConversation).await?;
        Response::ok(StartConversationResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn stop_conversation(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StopConversationRequest>,
    ) -> ServiceResult<StopConversationResponse> {
        let snap = self.command(ApiCommand::StopConversation).await?;
        Response::ok(StopConversationResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn led_test(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, LedTestRequest>,
    ) -> ServiceResult<LedTestResponse> {
        self.command(ApiCommand::LedTest).await?;
        Response::ok(LedTestResponse::default())
    }

    async fn clear_notification(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ClearNotificationRequest>,
    ) -> ServiceResult<ClearNotificationResponse> {
        let snap = self.command(ApiCommand::ClearNotification).await?;
        Response::ok(ClearNotificationResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn watch_status(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, WatchStatusRequest>,
    ) -> ServiceResult<ServiceStream<WatchStatusResponse>> {
        let info = self.info.clone();
        let started = self.started;
        let reminders = self.reminders.clone();
        let mut rx = self.status.clone();
        // The current state first, then one message per change until the brain is gone.
        rx.mark_changed();
        let stream = futures::stream::unfold(rx, move |mut rx| {
            let info = info.clone();
            let reminders = reminders.clone();
            async move {
                rx.changed().await.ok()?;
                let status = render(
                    &info,
                    started,
                    &rx.borrow_and_update(),
                    reminders.as_deref(),
                );
                let msg = WatchStatusResponse {
                    status: MessageField::some(status),
                    ..Default::default()
                };
                Some((Ok(msg), rx))
            }
        });
        Response::ok(Box::pin(stream))
    }

    async fn watch_ring(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, WatchRingRequest>,
    ) -> ServiceResult<ServiceStream<WatchRingResponse>> {
        let mut rx = self.ring.clone();
        // The current frame first, then the latest one after each interval
        // in which the ring changed.
        rx.mark_changed();
        let stream = futures::stream::unfold((rx, None), |(mut rx, sent)| async move {
            if let Some(sent) = sent {
                tokio::time::sleep_until(sent + RING_INTERVAL).await;
            }
            rx.changed().await.ok()?;
            let frame = *rx.borrow_and_update();
            let msg = WatchRingResponse {
                frame: frame.iter().flat_map(|p| [p.r, p.g, p.b]).collect(),
                ..Default::default()
            };
            Some((Ok(msg), (rx, Some(tokio::time::Instant::now()))))
        });
        Response::ok(Box::pin(stream))
    }

    async fn update_settings(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, UpdateSettingsRequest>,
    ) -> ServiceResult<UpdateSettingsResponse> {
        let percent = |name: &str, v: Option<u32>| {
            v.map(|v| crate::checks::percent(name, v))
                .transpose()
                .map_err(ConnectError::invalid_argument)
        };
        let wake_words = match request.wake_words.as_option() {
            Some(w) => {
                let ids: Vec<String> = w.ids.iter().map(|id| (*id).to_owned()).collect();
                self.status
                    .borrow()
                    .wake_words
                    .validate(&ids)
                    .map_err(ConnectError::invalid_argument)?;
                Some(ids)
            }
            None => None,
        };
        let friendly_name = request
            .friendly_name
            .map(crate::settings::check_friendly_name)
            .transpose()
            .map_err(ConnectError::invalid_argument)?;
        let hostname = request
            .hostname
            .map(crate::settings::check_hostname)
            .transpose()
            .map_err(ConnectError::invalid_argument)?;
        let time_zone = match request.time_zone {
            Some(z) => {
                let z = z.trim();
                if !self.info.time_zones.iter().any(|known| known == z) {
                    return Err(ConnectError::invalid_argument(format!(
                        "This satellite doesn't know the time zone {z}."
                    )));
                }
                Some(z.to_owned())
            }
            None => None,
        };
        let url = request
            .url
            .map(crate::settings::check_url)
            .transpose()
            .map_err(ConnectError::invalid_argument)?;
        let update_channel = match request.update_channel.map(|c| c.as_known()) {
            None => None,
            Some(Some(pinna_api::UpdateChannel::UPDATE_CHANNEL_STABLE)) => {
                Some(UpdateChannel::Stable)
            }
            Some(Some(pinna_api::UpdateChannel::UPDATE_CHANNEL_BETA)) => Some(UpdateChannel::Beta),
            Some(Some(pinna_api::UpdateChannel::UPDATE_CHANNEL_OFF)) => Some(UpdateChannel::Off),
            Some(_) => {
                return Err(ConnectError::invalid_argument(
                    "Choose stable, beta or off for Updates.",
                ));
            }
        };
        if update_channel.is_some() && matches!(self.updater.source(), Source::Manifest(_)) {
            return Err(ConnectError::failed_precondition(
                "pinnad.toml sets [update] manifest, which replaces the channel. Remove it there \
                 to choose a channel.",
            ));
        }
        let install_updates = match request.install_updates.map(|m| m.as_known()) {
            None => None,
            Some(Some(pinna_api::InstallUpdates::INSTALL_UPDATES_MANUALLY)) => {
                Some(InstallMode::Manually)
            }
            Some(Some(pinna_api::InstallUpdates::INSTALL_UPDATES_AUTOMATICALLY)) => {
                Some(InstallMode::Automatically)
            }
            Some(_) => {
                return Err(ConnectError::invalid_argument(
                    "Choose manually or automatically for Install updates.",
                ));
            }
        };
        let wake_sound_tone = match request.wake_sound_tone.map(|t| t.as_known()) {
            None => None,
            Some(Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_SOFT)) => {
                Some(crate::settings::WakeSoundTone::Soft)
            }
            Some(Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_LOW)) => {
                Some(crate::settings::WakeSoundTone::Low)
            }
            Some(Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_CLASSIC)) => {
                Some(crate::settings::WakeSoundTone::Classic)
            }
            Some(_) => {
                return Err(ConnectError::invalid_argument(
                    "Choose soft, low or classic for Wake sound tone.",
                ));
            }
        };
        let timer_alarm_sound = match request.timer_alarm_sound.map(|s| s.as_known()) {
            None => None,
            Some(Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BEEPS)) => {
                Some(crate::settings::TimerAlarmSound::Beeps)
            }
            Some(Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_CHIMES)) => {
                Some(crate::settings::TimerAlarmSound::Chimes)
            }
            Some(Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BELL)) => {
                Some(crate::settings::TimerAlarmSound::Bell)
            }
            Some(_) => {
                return Err(ConnectError::invalid_argument(
                    "Choose beeps, chimes or bell for Timer alarm sound.",
                ));
            }
        };
        let mut action_gestures = Vec::new();
        for (gesture, field) in [
            (Gesture::Press, &request.action_press),
            (Gesture::DoublePress, &request.action_double_press),
            (Gesture::Hold, &request.action_hold),
        ] {
            if let Some(g) = field.as_option() {
                action_gestures.push(gesture_change(gesture, g.action.as_known(), g.prompt)?);
            }
        }
        let baby_monitor_sensitivity = {
            use crate::monitor::noise::Sensitivity;
            use pinna_api::BabyMonitorSensitivity as Proto;
            match request.baby_monitor_sensitivity.map(|s| s.as_known()) {
                None => None,
                Some(Some(Proto::BABY_MONITOR_SENSITIVITY_LOW)) => Some(Sensitivity::Low),
                Some(Some(Proto::BABY_MONITOR_SENSITIVITY_MEDIUM)) => Some(Sensitivity::Medium),
                Some(Some(Proto::BABY_MONITOR_SENSITIVITY_HIGH)) => Some(Sensitivity::High),
                Some(_) => {
                    return Err(ConnectError::invalid_argument(
                        "Choose low, medium or high for the baby monitor's Sensitivity.",
                    ));
                }
            }
        };
        // Both ends together are what counts: a swap is one request.
        let install_window =
            if request.install_window_start.is_some() || request.install_window_end.is_some() {
                let time = |t: Option<&str>| {
                    t.map(parse_time)
                        .transpose()
                        .map_err(|e| ConnectError::invalid_argument(e.to_string()))
                };
                let current = self.status.borrow().settings.install_window();
                let start = time(request.install_window_start)?.unwrap_or(current.start());
                let end = time(request.install_window_end)?.unwrap_or(current.end());
                Some(
                    Window::new(start, end)
                        .map_err(|e| ConnectError::invalid_argument(e.to_string()))?,
                )
            } else {
                None
            };
        let mode = match request.mode.as_ref() {
            Some(value) => Some(match value.as_known() {
                Some(pinna_api::Mode::MODE_HOME_ASSISTANT) => crate::settings::Mode::HomeAssistant,
                Some(pinna_api::Mode::MODE_STANDALONE) => crate::settings::Mode::Standalone,
                _ => {
                    return Err(ConnectError::invalid_argument(
                        "mode must be home assistant or standalone",
                    ));
                }
            }),
            None => None,
        };
        let patch = SettingsPatch {
            update_channel,
            mode,
            wake_word: request.wake_word,
            wake_sensitivity: percent("wake_sensitivity", request.wake_sensitivity)?,
            led_brightness: percent("led_brightness", request.led_brightness)?,
            wake_words,
            friendly_name,
            hostname,
            time_zone,
            wake_sound: request.wake_sound,
            url,
            airplay: request.airplay,
            bluetooth: request.bluetooth,
            sendspin: request.sendspin,
            reply_volume: percent("reply_volume", request.reply_volume)?,
            reply_follows_volume: request.reply_follows_volume,
            listening_direction: request.listening_direction,
            group_messages: request.group_messages,
            calls: request.calls,
            install_updates,
            install_window,
            include_in_statistics: request.include_in_statistics,
            wake_sound_tone,
            timer_alarm_sound,
            action_gestures,
            baby_monitor_sensitivity,
        };
        if patch.reply_follows_volume == Some(true) && patch.reply_volume.is_some() {
            return Err(ConnectError::invalid_argument(
                "replies can't follow the volume and have their own volume at once",
            ));
        }
        let snap = self
            .command(|r| ApiCommand::UpdateSettings(patch, r))
            .await?;
        Response::ok(UpdateSettingsResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn list_time_zones(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListTimeZonesRequest>,
    ) -> ServiceResult<ListTimeZonesResponse> {
        Response::ok(ListTimeZonesResponse {
            zones: self.info.time_zones.to_vec(),
            ..Default::default()
        })
    }

    async fn list_satellites(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListSatellitesRequest>,
    ) -> ServiceResult<ListSatellitesResponse> {
        let seen = self.satellites.borrow().clone();
        // After one failed search the satellites found before are still
        // listed (satellites::run); the error shows once none are.
        if let Some(why) = &seen.error
            && seen.satellites.is_empty()
        {
            return Err(ConnectError::unavailable(format!(
                "Couldn't look for other satellites: {why}. The satellite tries again every minute."
            )));
        }
        // An announcement is unsigned: anyone can copy a member's MAC. The
        // key vouches for a member only at the address its last signed call
        // came from, and not for a dashboard address of its own, which the
        // link would follow (ADR 0029).
        let members: Vec<(String, std::net::IpAddr)> =
            self.group.as_ref().map_or_else(Vec::new, |group| {
                group
                    .member_addresses()
                    .into_iter()
                    .map(|(mac, address)| (satellites::mac_digits(&mac), address))
                    .collect()
            });
        Response::ok(ListSatellitesResponse {
            satellites: seen
                .satellites
                .into_iter()
                .map(|found| {
                    let mac = satellites::mac_digits(&found.mac);
                    let announced = |address: &std::net::IpAddr| {
                        found
                            .ipv4
                            .iter()
                            .any(|a| std::net::IpAddr::V4(*a) == *address)
                            || found
                                .ipv6
                                .iter()
                                .any(|a| std::net::IpAddr::V6(*a) == *address)
                    };
                    let group_member = found.url.is_empty()
                        && members
                            .iter()
                            .any(|(m, address)| *m == mac && announced(address));
                    pinna_api::Satellite {
                        group_member,
                        ..satellite(found)
                    }
                })
                .collect(),
            on_network: seen.on_network,
            searched: seen.searched,
            ..Default::default()
        })
    }

    async fn add_wake_word(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, AddWakeWordRequest>,
    ) -> ServiceResult<AddWakeWordResponse> {
        let model: &[u8] = request.model;
        if model.is_empty() {
            return Err(ConnectError::invalid_argument(
                "Choose a model file; this one is empty.",
            ));
        }
        if model.len() > MAX_MODEL_BYTES {
            return Err(ConnectError::invalid_argument(format!(
                "A wake word model may be at most {} MiB; this one is {} MiB.",
                MAX_MODEL_BYTES >> 20,
                model.len().div_ceil(1 << 20)
            )));
        }
        // The cheap rules first, for quick feedback; the brain checks them
        // again before it writes anything.
        let (threshold, phrase) = {
            let snap = self.status.borrow();
            let (phrase, _) = snap
                .wake_words
                .plan_custom(request.phrase)
                .map_err(|r| match r {
                    Refusal::Phrase(m) => ConnectError::invalid_argument(m),
                    Refusal::Full(m) => ConnectError::failed_precondition(m),
                })?;
            (snap.settings.wake_threshold(), phrase)
        };
        let staged = self
            .wake_checker
            .check(model, threshold)
            .await
            .map_err(|why| {
                if why == crate::wakewords::BUSY {
                    ConnectError::failed_precondition(why)
                } else {
                    ConnectError::invalid_argument(why)
                }
            })?;
        let (tx, rx) = oneshot::channel();
        let sent = self
            .inputs
            .send(Input::Api(ApiCommand::AddWakeWord {
                phrase,
                staged: staged.clone(),
                format: pinna_wakeword::ModelFormat::detect(model),
                sha256: crate::wakewords::sha256_hex(model),
                reply: tx,
            }))
            .await;
        let id = match sent {
            Ok(()) => rx
                .await
                .unwrap_or_else(|_| Err("pinnad is shutting down".into())),
            Err(_) => Err("pinnad is shutting down".into()),
        };
        match id {
            Ok(id) => Response::ok(AddWakeWordResponse {
                id,
                ..Default::default()
            }),
            Err(why) => {
                // A refusal leaves nothing behind.
                let _ = std::fs::remove_file(&staged);
                Err(ConnectError::failed_precondition(why))
            }
        }
    }

    async fn remove_wake_word(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, RemoveWakeWordRequest>,
    ) -> ServiceResult<RemoveWakeWordResponse> {
        let id = request.id.to_owned();
        self.command(|r| ApiCommand::RemoveWakeWord(id, r)).await?;
        Response::ok(RemoveWakeWordResponse::default())
    }

    async fn start_calibration(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StartCalibrationRequest>,
    ) -> ServiceResult<StartCalibrationResponse> {
        let snap = self.command(ApiCommand::StartCalibration).await?;
        Response::ok(StartCalibrationResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn start_bluetooth_pairing(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StartBluetoothPairingRequest>,
    ) -> ServiceResult<StartBluetoothPairingResponse> {
        let snap = self.command(ApiCommand::StartBluetoothPairing).await?;
        Response::ok(StartBluetoothPairingResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn stop_bluetooth_pairing(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StopBluetoothPairingRequest>,
    ) -> ServiceResult<StopBluetoothPairingResponse> {
        let snap = self.command(ApiCommand::StopBluetoothPairing).await?;
        Response::ok(StopBluetoothPairingResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn forget_bluetooth_device(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ForgetBluetoothDeviceRequest>,
    ) -> ServiceResult<ForgetBluetoothDeviceResponse> {
        let address = request.address.to_ascii_uppercase();
        if !crate::bluetooth::valid_address(&address) {
            return Err(ConnectError::invalid_argument(
                "address must look like 44:63:B6:7A:85:8B",
            ));
        }
        let snap = self
            .command(|r| ApiCommand::ForgetBluetoothDevice(address, r))
            .await?;
        Response::ok(ForgetBluetoothDeviceResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn report_bluetooth(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ReportBluetoothRequest>,
    ) -> ServiceResult<ReportBluetoothResponse> {
        if !from_device(ctx.peer_addr()) {
            return Err(ConnectError::permission_denied(
                "only the device's own Bluetooth bridge reports",
            ));
        }
        let bridge = crate::bluetooth::Bridge {
            ready: request.ready,
            address: request.address.to_owned(),
            devices: request
                .devices
                .iter()
                .map(|d| crate::bluetooth::Device {
                    address: d.address.to_owned(),
                    name: d.name.to_owned(),
                    connected: d.connected,
                })
                .collect(),
            error: request.error.to_owned(),
        };
        self.command(|r| ApiCommand::ReportBluetooth(bridge, r))
            .await?;
        Response::ok(ReportBluetoothResponse::default())
    }

    async fn set_ring_light(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SetRingLightRequest>,
    ) -> ServiceResult<SetRingLightResponse> {
        let brightness = request
            .brightness
            .map(|b| crate::checks::percent("brightness", b))
            .transpose()
            .map_err(ConnectError::invalid_argument)?;
        if request.rgb.is_some_and(|c| c > 0xff_ffff) {
            return Err(ConnectError::invalid_argument(
                "rgb must be a colour from 0x000000 to 0xffffff",
            ));
        }
        let effect = match request.effect {
            Some(name) => Some(LightEffect::from_name(name).ok_or_else(|| {
                ConnectError::invalid_argument(format!(
                    "effect must be one of {}",
                    LightEffect::NAMES.join(", ")
                ))
            })?),
            None => None,
        };
        let channel = |c: u32, shift: u32| ((c >> shift) & 0xff) as f32 / 255.0;
        let patch = RingLightPatch {
            on: request.on,
            brightness: brightness.map(|b| b as f32 / 100.0),
            rgb: request
                .rgb
                .map(|c| (channel(c, 16), channel(c, 8), channel(c, 0))),
            effect,
        };
        let snap = self.command(|r| ApiCommand::SetRingLight(patch, r)).await?;
        Response::ok(SetRingLightResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn control_media(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ControlMediaRequest>,
    ) -> ServiceResult<ControlMediaResponse> {
        use pinna_esphome::MediaPlayerCommand as C;
        let command = match request.command.as_known() {
            Some(MediaCommand::MEDIA_COMMAND_PLAY) => Some(C::Play),
            Some(MediaCommand::MEDIA_COMMAND_PAUSE) => Some(C::Pause),
            Some(MediaCommand::MEDIA_COMMAND_STOP) => Some(C::Stop),
            Some(MediaCommand::MEDIA_COMMAND_MUTE) => Some(C::Mute),
            Some(MediaCommand::MEDIA_COMMAND_UNMUTE) => Some(C::Unmute),
            Some(MediaCommand::MEDIA_COMMAND_UNSPECIFIED) if request.volume.is_some() => None,
            _ => {
                return Err(ConnectError::invalid_argument(
                    "command must be play, pause, stop, mute or unmute, unless volume is set",
                ));
            }
        };
        let volume = match request.volume {
            Some(v) if v > 100 => {
                return Err(ConnectError::invalid_argument(
                    "volume must be between 0 and 100",
                ));
            }
            v => v.map(|v| v as u8),
        };
        let snap = self
            .command(|r| ApiCommand::ControlMedia(command, volume, r))
            .await?;
        Response::ok(ControlMediaResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn play_media(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, PlayMediaRequest>,
    ) -> ServiceResult<PlayMediaResponse> {
        let url = crate::checks::media_url(request.url).map_err(ConnectError::invalid_argument)?;
        let snap = self.command(|r| ApiCommand::PlayMedia(url, r)).await?;
        Response::ok(PlayMediaResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn stop_calibration(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StopCalibrationRequest>,
    ) -> ServiceResult<StopCalibrationResponse> {
        let snap = self.command(ApiCommand::StopCalibration).await?;
        Response::ok(StopCalibrationResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }

    async fn get_network(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetNetworkRequest>,
    ) -> ServiceResult<GetNetworkResponse> {
        let interfaces = network::interfaces()
            .await
            .map_err(|e| ConnectError::unavailable(format!("reading network interfaces: {e:#}")))?;
        // Only where pinnad puts a renamed host back, which the page promises.
        let mdns_hostname = tokio::task::spawn_blocking(|| {
            crate::identity::watches_name()
                .then(crate::identity::published_hostname)
                .flatten()
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
        Response::ok(GetNetworkResponse {
            hostname: network::hostname(),
            interfaces,
            mdns_hostname,
            ..Default::default()
        })
    }

    async fn watch_logs(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, WatchLogsRequest>,
    ) -> ServiceResult<ServiceStream<WatchLogsResponse>> {
        let lines = logs::watch(request.after).map_err(log_error)?;
        let stream = lines.map(|line| {
            Ok(WatchLogsResponse {
                line: MessageField::some(line),
                ..Default::default()
            })
        });
        Response::ok(Box::pin(stream))
    }

    async fn list_logs(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ListLogsRequest>,
    ) -> ServiceResult<ListLogsResponse> {
        let query = logs::Query {
            before: request.before.to_owned(),
            limit: match request.limit {
                0 => 200,
                n => n.min(1000) as usize,
            },
            text: request.query.to_owned(),
            only_problems: request.only_problems,
        };
        let page = logs::page(&query, logs::PAGE_BUDGET)
            .await
            .map_err(log_error)?;
        Response::ok(ListLogsResponse {
            lines: page.lines,
            next: page.next,
            ..Default::default()
        })
    }

    async fn get_updates(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetUpdatesRequest>,
    ) -> ServiceResult<GetUpdatesResponse> {
        let mut resp = self.updater.get_updates().await;
        // The browser's own address is where a release is probably served.
        resp.suggested_manifest = match ctx.peer_addr().map(|a| a.ip().to_canonical()) {
            Some(IpAddr::V4(ip)) => format!("http://{ip}:8000/manifest.json"),
            Some(IpAddr::V6(ip)) => format!("http://[{ip}]:8000/manifest.json"),
            None => String::new(),
        };
        Response::ok(resp)
    }

    async fn check_for_updates(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, CheckForUpdatesRequest>,
    ) -> ServiceResult<CheckForUpdatesResponse> {
        self.updater.check().await?;
        Response::ok(CheckForUpdatesResponse::default())
    }

    async fn install_update(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, InstallUpdateRequest>,
    ) -> ServiceResult<InstallUpdateResponse> {
        let manifest = request.manifest.trim();
        if manifest.is_empty() {
            // The release the last check found (ADR 0022).
            self.updater
                .install_release(request.version.trim(), request.older, Origin::Dashboard)
                .await?;
            return Response::ok(InstallUpdateResponse::default());
        }
        let valid = url::Url::parse(manifest).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
        if !valid {
            return Err(ConnectError::invalid_argument(
                "the manifest must be an http:// or https:// URL",
            ));
        }
        self.updater.install(manifest)?;
        Response::ok(InstallUpdateResponse::default())
    }

    async fn watch_install(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, WatchInstallRequest>,
    ) -> ServiceResult<ServiceStream<WatchInstallResponse>> {
        let progress = self.updater.progress();
        let line = |line: String| WatchInstallResponse {
            stage: stage_of(&line).into(),
            line,
            ..Default::default()
        };
        let done = |ok: bool| WatchInstallResponse {
            done: true,
            ok,
            ..Default::default()
        };
        let history = futures::stream::iter(progress.history.into_iter().map(line));
        // Live lines until the done marker; `Lagged` just skips ahead.
        let tail: std::pin::Pin<Box<dyn Stream<Item = WatchInstallResponse> + Send>> =
            match (progress.live, progress.finished) {
                (Some(rx), _) => {
                    Box::pin(futures::stream::unfold(Some(rx), move |rx| async move {
                        let mut rx = rx?;
                        loop {
                            match rx.recv().await {
                                Ok(Event::Line(l)) => return Some((line(l), Some(rx))),
                                Ok(Event::Done { ok }) => return Some((done(ok), None)),
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    continue;
                                }
                                Err(_) => return None,
                            }
                        }
                    }))
                }
                (None, Some(ok)) => Box::pin(futures::stream::once(async move { done(ok) })),
                (None, None) => Box::pin(futures::stream::empty()),
            };
        Response::ok(Box::pin(history.chain(tail).map(Ok)))
    }

    async fn scan_wifi(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ScanWifiRequest>,
    ) -> ServiceResult<ScanWifiResponse> {
        Response::ok(ScanWifiResponse {
            networks: self.wifi.scan().await?,
            ..Default::default()
        })
    }

    async fn list_wifi(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ListWifiRequest>,
    ) -> ServiceResult<ListWifiResponse> {
        let list = self.wifi.list().await?;
        let state = self.hotspot.borrow().clone();
        Response::ok(ListWifiResponse {
            hotspot: state.name.unwrap_or_default(),
            has_hotspot: self.has_hotspot && !state.failing,
            ..list
        })
    }

    async fn join_wifi(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, JoinWifiRequest>,
    ) -> ServiceResult<ServiceStream<JoinWifiResponse>> {
        let req = request.to_owned_message();
        let join = wifi::check_join(&req, self.wifi.supports_sae())
            .map_err(ConnectError::invalid_argument)?;
        let live = self.wifi.join(join)?;
        // Until the final step; a lagging reader just skips ahead.
        let stream = futures::stream::unfold(Some(live), |rx| async move {
            let mut rx = rx?;
            loop {
                match rx.recv().await {
                    Ok(step) => {
                        let done = wifi::done(&step);
                        return Some((Ok(step), (!done).then_some(rx)));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return None,
                }
            }
        });
        Response::ok(Box::pin(stream))
    }

    async fn keep_wifi(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, KeepWifiRequest>,
    ) -> ServiceResult<KeepWifiResponse> {
        Response::ok(KeepWifiResponse {
            result: MessageField::some(self.wifi.keep(request.keep).await?),
            ..Default::default()
        })
    }

    async fn forget_wifi(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ForgetWifiRequest>,
    ) -> ServiceResult<ForgetWifiResponse> {
        Response::ok(ForgetWifiResponse {
            saved: self.wifi.forget(request.ssid).await?,
            ..Default::default()
        })
    }

    async fn set_active_slot(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SetActiveSlotRequest>,
    ) -> ServiceResult<SetActiveSlotResponse> {
        let slot = pinna_bootctl::slot::Slot::parse(request.slot)
            .map_err(|e| ConnectError::invalid_argument(format!("{e:#}")))?;
        self.updater.set_active(slot).await?;
        Response::ok(SetActiveSlotResponse::default())
    }

    async fn reboot(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, RebootRequest>,
    ) -> ServiceResult<RebootResponse> {
        self.updater
            .reboot("user")
            .await
            .map_err(|e| ConnectError::internal(format!("rebooting: {e:#}")))?;
        Response::ok(RebootResponse::default())
    }

    async fn factory_reset(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, FactoryResetRequest>,
    ) -> ServiceResult<FactoryResetResponse> {
        // The person typed the name: a reset never happens by a stray call.
        let (friendly, name) = {
            let s = self.status.borrow();
            (s.friendly_name.clone(), s.name.clone())
        };
        let typed = request.name.trim();
        let matches = |n: &str| !n.is_empty() && typed.eq_ignore_ascii_case(n.trim());
        if !matches(&friendly) && !matches(&name) {
            return Err(ConnectError::invalid_argument(format!(
                "Type the satellite's name, {friendly}, to confirm."
            )));
        }
        self.updater
            .factory_reset()
            .await
            .map_err(|e| ConnectError::internal(format!("factory reset: {e:#}")))?;
        Response::ok(FactoryResetResponse::default())
    }

    async fn get_security(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, GetSecurityRequest>,
    ) -> ServiceResult<GetSecurityResponse> {
        Response::ok(GetSecurityResponse {
            security: MessageField::some(self.auth()?.security(signed_in(&ctx))),
            ..Default::default()
        })
    }

    async fn set_dashboard_password(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, SetDashboardPasswordRequest>,
    ) -> ServiceResult<SetDashboardPasswordResponse> {
        let auth = self.auth()?;
        auth.set_password(
            caller(&ctx),
            request.new_password.to_owned(),
            request.current_password.to_owned(),
            request.grant.to_owned(),
        )
        .await?;
        Response::ok(SetDashboardPasswordResponse {
            // Every session ended, this caller's too: it signs in again.
            security: MessageField::some(auth.security(false)),
            ..Default::default()
        })
    }

    async fn remove_dashboard_password(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, RemoveDashboardPasswordRequest>,
    ) -> ServiceResult<RemoveDashboardPasswordResponse> {
        let auth = self.auth()?;
        auth.remove_password(
            caller(&ctx),
            request.current_password.to_owned(),
            request.grant.to_owned(),
        )
        .await?;
        Response::ok(RemoveDashboardPasswordResponse {
            security: MessageField::some(auth.security(false)),
            ..Default::default()
        })
    }

    async fn leave_dashboard_open(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, LeaveDashboardOpenRequest>,
    ) -> ServiceResult<LeaveDashboardOpenResponse> {
        let auth = self.auth()?;
        auth.leave_open().await?;
        Response::ok(LeaveDashboardOpenResponse {
            security: MessageField::some(auth.security(signed_in(&ctx))),
            ..Default::default()
        })
    }

    async fn start_confirmation(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, StartConfirmationRequest>,
    ) -> ServiceResult<StartConfirmationResponse> {
        // A press meant for the call must not grant a confirmation (ADR 0037).
        if self.status.borrow().call.is_some() {
            return Err(ConnectError::failed_precondition(
                "This satellite is in a call. Hang up first.",
            ));
        }
        let purpose = match request.purpose.as_known() {
            Some(pinna_api::ConfirmationPurpose::CONFIRMATION_PURPOSE_RECORDING) => {
                Purpose::Recording
            }
            Some(pinna_api::ConfirmationPurpose::CONFIRMATION_PURPOSE_DEBUGGING_TEXT) => {
                Purpose::DebuggingText
            }
            Some(pinna_api::ConfirmationPurpose::CONFIRMATION_PURPOSE_ENROLL) => Purpose::Enroll,
            _ => Purpose::Password,
        };
        let (id, seconds) =
            self.auth()?
                .start_confirmation(caller(&ctx), purpose, session_cookie(&ctx))?;
        Response::ok(StartConfirmationResponse {
            id,
            seconds,
            ..Default::default()
        })
    }

    async fn watch_confirmation(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, WatchConfirmationRequest>,
    ) -> ServiceResult<ServiceStream<WatchConfirmationResponse>> {
        let rx = self.auth()?.watch_confirmation(request.id)?;
        let started = std::time::Instant::now();
        // The state now, then once more when it changes, which ends it.
        let stream =
            futures::stream::unfold((rx, true, false), move |(mut rx, first, done)| async move {
                if done {
                    return None;
                }
                if !first {
                    rx.changed().await.ok()?;
                }
                let progress = rx.borrow_and_update().clone();
                let msg = match &progress {
                    ConfirmProgress::Waiting => WatchConfirmationResponse {
                        state: ConfirmationState::CONFIRMATION_STATE_WAITING.into(),
                        seconds_left: crate::auth::CONFIRM_WINDOW
                            .saturating_sub(started.elapsed())
                            .as_secs() as u32,
                        ..Default::default()
                    },
                    ConfirmProgress::Confirmed(grant) => WatchConfirmationResponse {
                        state: ConfirmationState::CONFIRMATION_STATE_CONFIRMED.into(),
                        grant: grant.clone(),
                        ..Default::default()
                    },
                    ConfirmProgress::Expired => WatchConfirmationResponse {
                        state: ConfirmationState::CONFIRMATION_STATE_EXPIRED.into(),
                        ..Default::default()
                    },
                    ConfirmProgress::Canceled => WatchConfirmationResponse {
                        state: ConfirmationState::CONFIRMATION_STATE_CANCELED.into(),
                        ..Default::default()
                    },
                };
                let done = !matches!(progress, ConfirmProgress::Waiting);
                Some((Ok(msg), (rx, false, done)))
            });
        Response::ok(Box::pin(stream))
    }

    async fn cancel_confirmation(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, CancelConfirmationRequest>,
    ) -> ServiceResult<CancelConfirmationResponse> {
        self.auth()?
            .cancel_confirmation(request.id, signed_in(&ctx))?;
        Response::ok(CancelConfirmationResponse::default())
    }

    async fn record_audio(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, RecordAudioRequest>,
    ) -> ServiceResult<ServiceStream<RecordAudioResponse>> {
        let auth = self.auth()?;
        let recorder = self
            .recorder
            .as_ref()
            .ok_or_else(|| ConnectError::unavailable("This satellite can't record."))?;
        crate::recording::check_seconds(request.seconds)?;
        // Before the grant is used up: a refusal doesn't cost a press.
        if let Some(refusal) = recorder.refusal() {
            return Err(refusal);
        }
        auth.take_recording_grant(request.grant, session_cookie(&ctx))?;
        let recording = recorder.start(caller(&ctx), request.seconds).await?;
        Response::ok(Box::pin(recording.into_stream()))
    }

    async fn stop_recording(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StopRecordingRequest>,
    ) -> ServiceResult<StopRecordingResponse> {
        if let Some(recorder) = &self.recorder {
            recorder.stop();
        }
        Response::ok(StopRecordingResponse::default())
    }

    async fn start_debugging(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, StartDebuggingRequest>,
    ) -> ServiceResult<StartDebuggingResponse> {
        let timeline = self.timeline()?;
        if !matches!(request.minutes, 15 | 60 | 480) {
            return Err(ConnectError::invalid_argument(
                "Choose 15, 60 or 480 minutes.",
            ));
        }
        let text = !request.text_grant.is_empty();
        if request.levels || text {
            // Mute stops them (ADR 0036): starting them muted would record
            // the speaker and nothing of the room.
            let muted = {
                let s = self.status.borrow();
                s.hw_muted || s.sw_muted
            };
            if muted {
                return Err(ConnectError::failed_precondition(
                    "Turn the microphones on to record the audio levels or what was said.",
                ));
            }
            let auth = self.auth()?;
            if !auth.security(false).password_set {
                return Err(ConnectError::failed_precondition(
                    "Set a dashboard password to record the audio levels or what was said.",
                ));
            }
            if !signed_in(&ctx) {
                return Err(ConnectError::unauthenticated(
                    "Sign in to record the audio levels or what was said.",
                ));
            }
            // Last: a refusal above doesn't cost a press.
            if text {
                auth.take_debugging_text_grant(request.text_grant, session_cookie(&ctx))?;
            }
        }
        timeline.start(caller(&ctx), request.minutes, request.levels, text);
        Response::ok(StartDebuggingResponse::default())
    }

    async fn stop_debugging(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, StopDebuggingRequest>,
    ) -> ServiceResult<StopDebuggingResponse> {
        self.timeline()?.stop(caller(&ctx));
        Response::ok(StopDebuggingResponse::default())
    }

    async fn watch_timeline(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, WatchTimelineRequest>,
    ) -> ServiceResult<ServiceStream<WatchTimelineResponse>> {
        Response::ok(Box::pin(self.timeline()?.watch().map(Ok)))
    }

    async fn create_token(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, CreateTokenRequest>,
    ) -> ServiceResult<CreateTokenResponse> {
        let kind = match request.kind.as_known() {
            Some(pinna_api::TokenKind::TOKEN_KIND_METRICS) => TokenKind::Metrics,
            Some(pinna_api::TokenKind::TOKEN_KIND_AGENT) => TokenKind::Agent,
            _ => {
                return Err(ConnectError::invalid_argument(
                    "kind must be metrics or agent.",
                ));
            }
        };
        let auth = self.auth()?;
        let token = auth.create_token(kind).await?;
        Response::ok(CreateTokenResponse {
            token,
            security: MessageField::some(auth.security(signed_in(&ctx))),
            ..Default::default()
        })
    }

    async fn sign_out_everywhere(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, SignOutEverywhereRequest>,
    ) -> ServiceResult<SignOutEverywhereResponse> {
        let auth = self.auth()?;
        auth.sign_out_everywhere().await?;
        Response::ok(SignOutEverywhereResponse {
            security: MessageField::some(auth.security(false)),
            ..Default::default()
        })
    }

    async fn open_home_assistant_window(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, OpenHomeAssistantWindowRequest>,
    ) -> ServiceResult<OpenHomeAssistantWindowResponse> {
        let auth = self.auth()?;
        auth.open_home_assistant_window()?;
        Response::ok(OpenHomeAssistantWindowResponse {
            security: MessageField::some(auth.security(signed_in(&ctx))),
            ..Default::default()
        })
    }

    async fn allow_group_join(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, AllowGroupJoinRequest>,
    ) -> ServiceResult<AllowGroupJoinResponse> {
        let auth = self.auth()?;
        auth.allow_group_join()?;
        Response::ok(AllowGroupJoinResponse {
            security: MessageField::some(auth.security(signed_in(&ctx))),
            ..Default::default()
        })
    }

    async fn hang_up(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, HangUpRequest>,
    ) -> ServiceResult<HangUpResponse> {
        let snap = self.command(ApiCommand::HangUp).await?;
        Response::ok(HangUpResponse {
            status: MessageField::some(self.render(&snap)),
            ..Default::default()
        })
    }
}

/// A call as the status shows it (ADR 0037): its state, the other member and
/// when that state began, as wall-clock time.
fn call_view(v: &crate::call::machine::View, now: Instant) -> pinna_api::Call {
    use crate::call::machine::Phase;
    let state = match v.phase {
        Phase::Ringing => pinna_api::CallState::CALL_STATE_RINGING,
        Phase::Calling => pinna_api::CallState::CALL_STATE_CALLING,
        Phase::Connected => pinna_api::CallState::CALL_STATE_CONNECTED,
    };
    let wall = SystemTime::now()
        .checked_sub(now.saturating_duration_since(v.since))
        .unwrap_or(UNIX_EPOCH);
    pinna_api::Call {
        state: state.into(),
        mac: v.peer.as_ref().map(|p| p.mac.clone()).unwrap_or_default(),
        name: v.peer.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
        since_unix_ms: wall
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
        everyone: v.everyone,
        ..Default::default()
    }
}

/// A call that ended, as the status keeps it for 10 seconds (ADR 0037): the
/// other member, why it ended, and when.
fn call_end_view(e: &crate::call::Ended, now: Instant) -> pinna_api::Call {
    use crate::call::{EndReason, Refusal};
    use pinna_api::{CallEnd, CallRefusal};
    let end = match e.reason {
        EndReason::HungUp | EndReason::Restarting => CallEnd::CALL_END_HUNG_UP,
        EndReason::Declined => CallEnd::CALL_END_DECLINED,
        EndReason::Unanswered => CallEnd::CALL_END_UNANSWERED,
        EndReason::AnsweredElsewhere => CallEnd::CALL_END_ANSWERED_ELSEWHERE,
        EndReason::Muted => CallEnd::CALL_END_MUTED,
        EndReason::NoSpeech => CallEnd::CALL_END_NO_SPEECH,
        EndReason::TimeLimit => CallEnd::CALL_END_TIME_LIMIT,
        EndReason::NoAudio => CallEnd::CALL_END_NO_AUDIO,
        EndReason::CallsOff => CallEnd::CALL_END_CALLS_OFF,
        EndReason::Refused => CallEnd::CALL_END_REFUSED,
    };
    let refusal = e
        .refusal
        .map_or(CallRefusal::CALL_REFUSAL_UNSPECIFIED, |r| match r {
            Refusal::CallsOff => CallRefusal::CALL_REFUSAL_CALLS_OFF,
            Refusal::Muted => CallRefusal::CALL_REFUSAL_MUTED,
            Refusal::Busy => CallRefusal::CALL_REFUSAL_BUSY,
            Refusal::Mode => CallRefusal::CALL_REFUSAL_MODE,
            Refusal::Password => CallRefusal::CALL_REFUSAL_PASSWORD,
            Refusal::Unavailable => CallRefusal::CALL_REFUSAL_UNAVAILABLE,
        });
    let wall = SystemTime::now()
        .checked_sub(now.saturating_duration_since(e.at))
        .unwrap_or(UNIX_EPOCH);
    pinna_api::Call {
        state: pinna_api::CallState::CALL_STATE_ENDED.into(),
        mac: e.peer.as_ref().map(|p| p.mac.clone()).unwrap_or_default(),
        name: e.peer.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
        since_unix_ms: wall
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
        everyone: e.everyone,
        end: end.into(),
        refusal: refusal.into(),
        ..Default::default()
    }
}

fn log_error(e: logs::Error) -> ConnectError {
    match e {
        logs::Error::Cursor(_) => ConnectError::invalid_argument(e.to_string()),
        _ => ConnectError::unavailable(e.to_string()),
    }
}

/// Where a call came from, for the failed-login record.
pub(crate) fn caller(ctx: &RequestContext) -> IpAddr {
    ctx.peer_addr()
        .map_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), |a| {
            a.ip().to_canonical()
        })
}

/// The call carries a valid session (the web listener's check says so).
fn signed_in(ctx: &RequestContext) -> bool {
    ctx.extensions()
        .get::<Session>()
        .is_some_and(|s| s.signed_in)
}

/// The cookie value of the session the call carries, which a recording's
/// grant is bound to (ADR 0030).
pub(crate) fn session_cookie(ctx: &RequestContext) -> Option<&str> {
    ctx.extensions()
        .get::<Session>()
        .and_then(|s| s.cookie.as_deref())
}

/// The ConnectRPC routes; shared by the loopback API and the dashboard listener.
pub fn router(api: Arc<DeviceApi>) -> Router {
    Router::new().add_service(api)
}

/// Bind `listen` and serve the API in the background; returns the bound address.
pub async fn start(api: Arc<DeviceApi>, listen: &str) -> Result<SocketAddr> {
    let router = router(api);
    let server = Server::bind(listen)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
        .with_context(|| format!("binding the API on {listen}"))?;
    let addr = server.local_addr()?;
    tokio::spawn(async move {
        if let Err(e) = server.serve(router).await {
            tracing::error!("API server stopped: {e}");
        }
    });
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use connectrpc::client::{ClientConfig, HttpClient};
    use pinna_api::{DeviceServiceClient, Phase};
    use pinna_esphome::{DeviceConfig, HaCommand, TimerEventType};

    use super::*;
    use crate::leds::LedState;
    use crate::voice::{Brain, Options, Shared};

    type Client = DeviceServiceClient<HttpClient>;

    #[test]
    fn an_ended_call_shows_why_and_the_member_s_refusal() {
        use crate::call::{EndReason, Ended, Member, Refusal};
        let now = Instant::now();
        let ended = Ended {
            peer: Some(Member {
                mac: "02:00:00:00:00:01".into(),
                name: "Kitchen".into(),
            }),
            everyone: false,
            reason: EndReason::Refused,
            refusal: Some(Refusal::Busy),
            at: now,
        };
        let call = call_end_view(&ended, now);
        assert_eq!(call.state, pinna_api::CallState::CALL_STATE_ENDED);
        assert_eq!(call.name, "Kitchen");
        assert_eq!(call.end, pinna_api::CallEnd::CALL_END_REFUSED);
        assert_eq!(call.refusal, pinna_api::CallRefusal::CALL_REFUSAL_BUSY);
        assert!(call.since_unix_ms > 0);
    }

    static NEXT_DEVICE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// The real brain without audio or LED backends, served on an ephemeral port.
    async fn start_device() -> (Client, mpsc::Sender<Input>) {
        start_device_with(Updater::new(UpdaterPaths::default())).await
    }

    async fn start_device_with(updater: impl Into<Arc<Updater>>) -> (Client, mpsc::Sender<Input>) {
        start_device_inner(updater, None, None, None, None).await
    }

    async fn start_device_inner(
        updater: impl Into<Arc<Updater>>,
        wifi: Option<crate::wifi::Wifi>,
        sats: Option<watch::Receiver<satellites::Seen>>,
        wake: Option<(crate::wakewords::Catalogue, Checker)>,
        sendspin: Option<crate::sendspin::Setup>,
    ) -> (Client, mpsc::Sender<Input>) {
        start_device_full(updater, wifi, sats, wake, sendspin, false).await
    }

    /// `brain_updates`: the brain restarts the satellite after an install, as
    /// on the device; most tests leave that out.
    async fn start_device_full(
        updater: impl Into<Arc<Updater>>,
        wifi: Option<crate::wifi::Wifi>,
        sats: Option<watch::Receiver<satellites::Seen>>,
        wake: Option<(crate::wakewords::Catalogue, Checker)>,
        sendspin: Option<crate::sendspin::Setup>,
        brain_updates: bool,
    ) -> (Client, mpsc::Sender<Input>) {
        let updater: Arc<Updater> = updater.into();
        let (catalogue, checker) = match wake {
            Some((catalogue, checker)) => (Arc::new(catalogue), checker),
            None => (crate::wakewords::test_catalogue(), Checker::disabled()),
        };
        let mut dc = DeviceConfig::new("pinna-test", [2, 0, 0, 0xaa, 0xbb, 0xcc]);
        dc.port = 0;
        let (esp, _ha) = pinna_esphome::serve(dc).await.unwrap();
        let (led_tx, _led_rx) = watch::channel(LedState::default());
        let (status_tx, status_rx) = watch::channel(Snapshot::default());
        let (in_tx, in_rx) = mpsc::channel(64);
        let brain = Brain::new(
            esp,
            None,
            Arc::new(Shared::default()),
            led_tx,
            status_tx,
            in_tx.clone(),
            Options {
                reminders: None,
                key_file: std::env::temp_dir().join("pinnad-api-test-key"),
                wake_words: catalogue,
                active_wake_words: vec!["alexa_v0.1".into()],
                keywords: None,
                defaults: crate::voice::Defaults {
                    node_name: "pinna-test".into(),
                    friendly_name: "Echo Dot aabbcc".into(),
                    default_name: true,
                    wake_sound: false,
                    update_channel: crate::updates::UpdateChannel::Off,
                },
                mdns: None,
                encrypted: false,
                has_hw_privacy: false,
                privacy_trigger: Vec::new(),
                mute_lamp: None,
                // One file per device: tests run in parallel, and a failed
                // save is an error.
                settings_file: std::env::temp_dir().join(format!(
                    "pinnad-api-test-{}-{}/settings.toml",
                    std::process::id(),
                    NEXT_DEVICE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                )),
                airplay: false,
                bluetooth: false,
                sendspin,
                settings: crate::settings::Settings {
                    volume: 40,
                    ..Default::default()
                },
                updates: brain_updates.then(|| updater.clone()),
            },
        );
        tokio::spawn(brain.run(in_rx));
        let info = Info {
            version: "0.1.0".into(),
            mac: "02:00:00:AA:BB:CC".into(),
            time_zones: Arc::new(vec!["Europe/Berlin".into(), "UTC".into()]),
            audio_backend: "none".into(),
            led_backend: "none".into(),
            model: "echo-dot-2".into(),
            virtual_device: false,
            last_boot: boot::LastBoot::cold(),
            key_from_image: false,
        };
        let mut api = DeviceApi::with_updater(info, status_rx, in_tx.clone(), updater)
            .with_wake_checker(checker);
        if let Some(w) = wifi {
            api = api.with_wifi(w);
        }
        if let Some(rx) = sats {
            api = api.with_satellites(rx);
        }
        let addr = start(Arc::new(api), "127.0.0.1:0").await.unwrap();
        let config = ClientConfig::new(format!("http://{addr}").parse().unwrap());
        (Client::new(HttpClient::plaintext(), config), in_tx)
    }

    async fn status(c: &Client) -> Status {
        let resp = c.get_status(GetStatusRequest::default()).await.unwrap();
        resp.into_view()
            .to_owned_message()
            .status
            .into_option()
            .unwrap()
    }

    #[tokio::test]
    async fn every_rpc_takes_effect() {
        let (c, inputs) = start_device().await;

        let s = status(&c).await;
        assert_eq!(s.name, "pinna-test");
        assert_eq!(s.mac, "02:00:00:AA:BB:CC");
        assert_eq!(s.volume, 40);
        assert_eq!(s.phase, Phase::PHASE_IDLE);
        assert_eq!(s.audio_backend, "none");
        assert_eq!(s.wake_word.as_option().unwrap().phrase, "Alexa");
        assert!(!s.muted && !s.ha_connected && !s.voice_subscribed);

        c.set_volume(pinna_api::SetVolumeRequest {
            percent: 73,
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(status(&c).await.volume, 73);
        let err = c
            .set_volume(pinna_api::SetVolumeRequest {
                percent: 101,
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);

        c.set_mute(pinna_api::SetMuteRequest {
            muted: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let s = status(&c).await;
        assert!(s.muted && s.software_muted && !s.hardware_muted);
        c.set_mute(pinna_api::SetMuteRequest {
            muted: false,
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(!status(&c).await.muted);

        // Without a Home Assistant voice subscription there is nothing to start.
        let err = c
            .start_conversation(StartConversationRequest::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);

        inputs
            .send(Input::Ha(HaCommand::ClientConnected {
                peer: "test".into(),
            }))
            .await
            .unwrap();
        inputs
            .send(Input::Ha(HaCommand::VoiceSubscribed(true)))
            .await
            .unwrap();
        c.start_conversation(StartConversationRequest::default())
            .await
            .unwrap();
        let s = status(&c).await;
        assert!(s.ha_connected && s.voice_subscribed);
        assert_eq!(s.phase, Phase::PHASE_LISTENING);

        c.stop_conversation(StopConversationRequest::default())
            .await
            .unwrap();
        assert_eq!(status(&c).await.phase, Phase::PHASE_IDLE);

        c.led_test(LedTestRequest::default()).await.unwrap();
    }

    /// Set the software mute through the brain: also orders after earlier inputs.
    async fn set_mute(c: &Client, muted: bool) -> Status {
        c.set_mute(pinna_api::SetMuteRequest {
            muted,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_view()
        .to_owned_message()
        .status
        .into_option()
        .unwrap()
    }

    #[tokio::test]
    async fn notification_clears_on_what_the_ring_shows() {
        use pinna_hal::buttons::{Button, ButtonEvent};
        let (c, inputs) = start_device().await;
        let on = Input::Ha(HaCommand::Switch {
            object_id: "notification".into(),
            on: true,
        });
        let action = || Input::Button(ButtonEvent::Press(Button::Action));

        inputs.send(on).await.unwrap();
        assert!(set_mute(&c, false).await.notification);

        // Muted, the ring is red: the press doesn't clear what it hides.
        set_mute(&c, true).await;
        inputs.send(action()).await.unwrap();
        assert!(set_mute(&c, false).await.notification);

        // A running timer's arc shows above it: the press doesn't clear it.
        inputs
            .send(Input::Ha(HaCommand::Timer {
                event: TimerEventType::Started,
                id: "t1".into(),
                name: String::new(),
                total_seconds: 60,
                seconds_left: 60,
                is_active: true,
            }))
            .await
            .unwrap();
        inputs.send(action()).await.unwrap();
        assert!(set_mute(&c, false).await.notification);
        inputs
            .send(Input::Ha(HaCommand::Timer {
                event: TimerEventType::Cancelled,
                id: "t1".into(),
                name: String::new(),
                total_seconds: 60,
                seconds_left: 60,
                is_active: false,
            }))
            .await
            .unwrap();

        // Shown: the press clears it instead of starting a request.
        inputs.send(action()).await.unwrap();
        let s = set_mute(&c, false).await;
        assert!(!s.notification);
        assert_eq!(s.phase, Phase::PHASE_IDLE);

        // From the dashboard.
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "notification".into(),
                on: true,
            }))
            .await
            .unwrap();
        let s = c
            .clear_notification(ClearNotificationRequest::default())
            .await
            .unwrap()
            .into_view()
            .to_owned_message()
            .status
            .into_option()
            .unwrap();
        assert!(!s.notification);
    }

    async fn next<B>(
        stream: &mut connectrpc::client::ServerStream<
            B,
            pinna_api::WatchStatusResponseView<'static>,
        >,
    ) -> Status
    where
        B: connectrpc::http_body::Body<Data = buffa::bytes::Bytes> + Unpin,
        B::Error: std::fmt::Display,
    {
        let msg = tokio::time::timeout(
            Duration::from_secs(5),
            stream.message::<WatchStatusResponse>(),
        )
        .await
        .expect("no status update")
        .unwrap()
        .expect("stream ended");
        msg.to_owned_message().status.into_option().unwrap()
    }

    #[tokio::test]
    async fn wake_words_from_the_dashboard_and_home_assistant() {
        let (c, inputs) = start_device().await;
        let words = |ids: &[&str]| pinna_api::UpdateSettingsRequest {
            wake_words: MessageField::some(pinna_api::WakeWordIds {
                ids: ids.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let update = async |req: pinna_api::UpdateSettingsRequest| {
            c.update_settings(req).await.map(|r| {
                r.into_view()
                    .to_owned_message()
                    .status
                    .into_option()
                    .unwrap()
            })
        };
        let active = |s: &Status| s.settings.as_option().unwrap().wake_words.clone();
        let phrase = |s: &Status| s.wake_word.as_option().unwrap().phrase.clone();

        let s = status(&c).await;
        assert_eq!(active(&s), ["alexa_v0.1"]);
        assert_eq!(phrase(&s), "Alexa");
        let offered: Vec<_> = s
            .wake_word
            .as_option()
            .unwrap()
            .available
            .iter()
            .map(|w| (w.id.clone(), w.phrase.clone()))
            .collect();
        assert_eq!(
            offered,
            [
                ("alexa_v0.1".to_string(), "Alexa".to_string()),
                ("hey_jarvis_v0.1".to_string(), "Hey Jarvis".to_string())
            ]
        );

        // Without Home Assistant, the dashboard chooses.
        let s = update(words(&["hey_jarvis_v0.1", "alexa_v0.1"]))
            .await
            .unwrap();
        assert_eq!(active(&s), ["hey_jarvis_v0.1", "alexa_v0.1"]);
        assert_eq!(phrase(&s), "Hey Jarvis or Alexa");
        let s = update(words(&[])).await.unwrap();
        assert!(active(&s).is_empty());
        assert_eq!(phrase(&s), "");
        // Leaving the field out leaves the words alone.
        let s = update(Default::default()).await.unwrap();
        assert!(active(&s).is_empty());

        for bad in [
            &["gone"][..],
            &["alexa_v0.1", "alexa_v0.1"],
            &["alexa_v0.1", "hey_jarvis_v0.1", "alexa_v0.1"],
        ] {
            let err = update(words(bad)).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument, "{bad:?}");
        }

        // While Home Assistant is connected, it chooses.
        inputs
            .send(Input::Ha(HaCommand::ClientConnected { peer: "ha".into() }))
            .await
            .unwrap();
        let err = update(words(&["alexa_v0.1"])).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert!(
            err.message
                .unwrap_or_default()
                .contains("Home Assistant chooses")
        );
        inputs
            .send(Input::Ha(HaCommand::SetActiveWakeWords(vec![
                "alexa_v0.1".into(),
                "hey_jarvis_v0.1".into(),
            ])))
            .await
            .unwrap();
        // An empty update goes through the same queue, after Home Assistant's choice.
        let s = update(Default::default()).await.unwrap();
        assert_eq!(active(&s), ["alexa_v0.1", "hey_jarvis_v0.1"]);
    }

    /// A device whose custom words live in a temporary directory, and whose
    /// model test gives `verdict`. Returns the directory too.
    async fn start_device_with_custom_words(
        verdict: Result<(), String>,
    ) -> (Client, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "pinnad-api-custom-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        let models = root.join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("alexa_v0.1.onnx"), b"").unwrap();
        let dir = root.join("wakewords");
        let cfg = crate::config::Wake {
            models,
            ..Default::default()
        };
        let catalogue = crate::wakewords::Catalogue::open(&cfg, &dir);
        let checker = Checker::fake(dir.clone(), verdict, Duration::ZERO);
        let (c, _) = start_device_inner(
            Updater::new(UpdaterPaths::default()),
            None,
            None,
            Some((catalogue, checker)),
            None,
        )
        .await;
        (c, dir)
    }

    fn add_request(phrase: &str, model: &[u8]) -> pinna_api::AddWakeWordRequest {
        pinna_api::AddWakeWordRequest {
            phrase: phrase.into(),
            model: model.to_vec(),
            ..Default::default()
        }
    }

    fn offered(s: &Status) -> Vec<(String, bool, String)> {
        s.wake_word
            .as_option()
            .unwrap()
            .available
            .iter()
            .map(|w| (w.id.clone(), w.custom, w.error.clone()))
            .collect()
    }

    #[tokio::test]
    async fn a_custom_wake_word_is_added_chosen_and_removed() {
        let (c, dir) = start_device_with_custom_words(Ok(())).await;
        let added = c
            .add_wake_word(add_request("  Hey Custom ", b"a model"))
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert_eq!(added.id, "custom_hey_custom");
        assert!(dir.join("custom_hey_custom.onnx").exists());
        let index = std::fs::read_to_string(dir.join("index.toml")).unwrap();
        assert!(
            index.contains("Hey Custom") && index.contains("sha256"),
            "{index}"
        );
        // Only the model and the index are left: the staged upload moved.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let s = status(&c).await;
        assert_eq!(
            offered(&s),
            [
                ("alexa_v0.1".into(), false, String::new()),
                ("custom_hey_custom".into(), true, String::new())
            ]
        );

        // The word is on offer, not active, until someone chooses it.
        assert_eq!(s.settings.as_option().unwrap().wake_words, ["alexa_v0.1"]);
        c.update_settings(pinna_api::UpdateSettingsRequest {
            wake_words: MessageField::some(pinna_api::WakeWordIds {
                ids: vec!["custom_hey_custom".into()],
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = status(&c).await;
        assert_eq!(s.wake_word.as_option().unwrap().phrase, "Hey Custom");

        // The same phrase again, ignoring case, is refused.
        let err = c
            .add_wake_word(add_request("hey custom", b"a model"))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);

        // Removing it drops it from the active words, and deletes its files.
        c.remove_wake_word(pinna_api::RemoveWakeWordRequest {
            id: "custom_hey_custom".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = status(&c).await;
        assert_eq!(offered(&s).len(), 1);
        assert!(s.settings.as_option().unwrap().wake_words.is_empty());
        assert!(!dir.join("custom_hey_custom.onnx").exists());
        assert!(
            !std::fs::read_to_string(dir.join("index.toml"))
                .unwrap()
                .contains("Hey")
        );

        // Only a custom word can be removed.
        for id in ["alexa_v0.1", "gone"] {
            let err = c
                .remove_wake_word(pinna_api::RemoveWakeWordRequest {
                    id: id.into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
            assert_eq!(
                err.message.unwrap_or_default(),
                format!("This satellite has no custom wake word \"{id}\".")
            );
        }
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn a_refused_upload_leaves_nothing_behind() {
        let (c, dir) =
            start_device_with_custom_words(Err("This model wakes on noise.".into())).await;
        let err = c
            .add_wake_word(add_request("Hey Custom", b"a model"))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        assert_eq!(
            err.message.unwrap_or_default(),
            "This model wakes on noise."
        );
        assert_eq!(offered(&status(&c).await).len(), 1);
        assert!(!dir.exists() || std::fs::read_dir(&dir).unwrap().count() == 0);

        let too_big = vec![0; crate::wakewords::MAX_MODEL_BYTES + 1];
        for (phrase, model, want) in [
            ("Hey Custom", &[][..], "empty"),
            (
                "Hey Custom",
                &too_big[..],
                "at most 2 MiB; this one is 3 MiB",
            ),
            ("x", b"a model", "2 to 40"),
            ("Alexa", b"a model", "already has"),
        ] {
            let err = c
                .add_wake_word(add_request(phrase, model))
                .await
                .unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
            let message = err.message.unwrap_or_default();
            assert!(message.contains(want), "{message}");
        }
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn standalone_mode_is_refused_until_the_assistant_is_ready() {
        let (c, _inputs) = start_device().await;
        let before = status(&c).await;
        assert_eq!(
            before.mode.as_known(),
            Some(pinna_api::Mode::MODE_HOME_ASSISTANT)
        );
        assert_eq!(
            before.settings.as_option().unwrap().mode.as_known(),
            Some(pinna_api::Mode::MODE_HOME_ASSISTANT)
        );

        let err = c
            .update_settings(UpdateSettingsRequest {
                mode: Some(buffa::EnumValue::Known(pinna_api::Mode::MODE_STANDALONE)),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert_eq!(
            err.message.as_deref(),
            Some(
                "Set up speech-to-text, the brain and text-to-speech under Assistant and check them first."
            )
        );
        assert_eq!(
            status(&c).await.mode.as_known(),
            Some(pinna_api::Mode::MODE_HOME_ASSISTANT)
        );
    }

    #[tokio::test]
    async fn update_settings_round_trip() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let before = settings(status(&c).await);
        assert!(before.wake_word);

        let s = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                wake_sensitivity: Some(70),
                led_brightness: Some(40),
                wake_word: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_view()
            .to_owned_message()
            .status
            .into_option()
            .unwrap();
        let after = settings(s);
        assert_eq!(
            (
                after.wake_sensitivity,
                after.led_brightness,
                after.wake_word
            ),
            (70, 40, false)
        );

        let err = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                led_brightness: Some(101),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        assert_eq!(settings(status(&c).await).led_brightness, 40);
    }

    #[tokio::test]
    async fn name_wake_sound_and_url_round_trip() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let before = settings(status(&c).await);
        assert_eq!(before.friendly_name, "Echo Dot aabbcc");
        assert!(before.default_name && !before.wake_sound);
        assert!(before.url.is_empty());

        let update = async |req: pinna_api::UpdateSettingsRequest| {
            c.update_settings(req).await.map(|r| {
                settings(
                    r.into_view()
                        .to_owned_message()
                        .status
                        .into_option()
                        .unwrap(),
                )
            })
        };
        let after = update(pinna_api::UpdateSettingsRequest {
            friendly_name: Some("  Küche ".into()),
            wake_sound: Some(true),
            url: Some(" HTTPS://Dot.Example.com:443 ".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(after.friendly_name, "Küche");
        assert!(!after.default_name && after.wake_sound);
        assert_eq!(after.url, "https://dot.example.com/");

        for bad in [
            pinna_api::UpdateSettingsRequest {
                friendly_name: Some(" ".into()),
                ..Default::default()
            },
            pinna_api::UpdateSettingsRequest {
                url: Some("dot.example.com".into()),
                ..Default::default()
            },
            pinna_api::UpdateSettingsRequest {
                url: Some("http://dot.example.com/admin".into()),
                ..Default::default()
            },
        ] {
            let err = update(bad).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        }
        // The rejected ones changed nothing.
        let same = update(pinna_api::UpdateSettingsRequest::default())
            .await
            .unwrap();
        assert_eq!(same.url, "https://dot.example.com/");
        // An empty address clears it; the rest stays.
        let cleared = update(pinna_api::UpdateSettingsRequest {
            url: Some(" ".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(cleared.url.is_empty());
        assert_eq!(cleared.friendly_name, "Küche");
    }

    #[tokio::test]
    async fn satellites_come_from_the_last_search() {
        let (tx, rx) = watch::channel(satellites::Seen::default());
        let (c, _inputs) = start_device_inner(
            Updater::new(UpdaterPaths::default()),
            None,
            Some(rx),
            None,
            None,
        )
        .await;
        let list = async || {
            c.list_satellites(pinna_api::ListSatellitesRequest::default())
                .await
                .map(|r| r.into_view().to_owned_message())
        };
        let r = list().await.unwrap();
        assert!(!r.searched && r.satellites.is_empty(), "nothing asked yet");
        let kitchen = satellites::Found {
            name: "kitchen".into(),
            host: "kitchen".into(),
            friendly_name: "Kitchen".into(),
            board: "Echo Dot (2nd Gen)".into(),
            mac: "02:00:00:00:00:0a".into(),
            version: "0.9.0".into(),
            web_port: 80,
            url: "https://kitchen.example.com/".into(),
            ipv4: vec![std::net::Ipv4Addr::new(192, 168, 1, 20)],
            ipv6: vec![],
            group: Some(String::new()),
            peer_port: None,
            missed: 0,
        };
        tx.send_replace(satellites::Seen {
            searched: true,
            on_network: true,
            satellites: vec![kitchen],
            error: None,
            search: 1,
        });
        let r = list().await.unwrap();
        assert!(r.searched && r.on_network);
        assert_eq!(r.satellites.len(), 1);
        assert_eq!(r.satellites[0].url, "https://kitchen.example.com/");
        assert_eq!(r.satellites[0].ipv4, ["192.168.1.20"]);
        // An error doesn't hide the satellites still listed; with none, it says why.
        tx.send_modify(|s| s.error = Some("opening a UDP socket".into()));
        assert_eq!(list().await.unwrap().satellites.len(), 1);
        tx.send_modify(|s| s.satellites.clear());
        let e = list().await.unwrap_err();
        assert_eq!(e.code, connectrpc::ErrorCode::Unavailable);
        assert!(
            e.message.as_deref().unwrap_or_default().contains("UDP"),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn hostname_renames_the_node() {
        let (c, _inputs) = start_device().await;
        assert_eq!(status(&c).await.name, "pinna-test");
        let rename = async |name: &str| {
            c.update_settings(pinna_api::UpdateSettingsRequest {
                hostname: Some(name.into()),
                ..Default::default()
            })
            .await
        };
        let r = rename(" Kitchen-Dot ").await.unwrap();
        let renamed = r
            .into_view()
            .to_owned_message()
            .status
            .into_option()
            .unwrap();
        assert_eq!(renamed.name, "kitchen-dot");
        assert_eq!(status(&c).await.name, "kitchen-dot");
        for bad in ["", "kitchen.local", "-x", "a b"] {
            let err = rename(bad).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument, "{bad:?}");
        }
        assert_eq!(status(&c).await.name, "kitchen-dot");
    }

    #[tokio::test]
    async fn time_zone_is_one_the_satellite_has() {
        let (c, _inputs) = start_device().await;
        let set = async |zone: &str| {
            c.update_settings(pinna_api::UpdateSettingsRequest {
                time_zone: Some(zone.into()),
                ..Default::default()
            })
            .await
        };
        let zone = async || status(&c).await.settings.into_option().unwrap().time_zone;
        assert_eq!(zone().await, "UTC");
        set(" Europe/Berlin ").await.unwrap();
        assert_eq!(zone().await, "Europe/Berlin");
        let err = set("Mars/Olympus").await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        assert!(err.message.unwrap().contains("Mars/Olympus"));
        assert_eq!(zone().await, "Europe/Berlin");
        let listed = c
            .list_time_zones(pinna_api::ListTimeZonesRequest::default())
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert_eq!(listed.zones, ["Europe/Berlin", "UTC"]);
    }

    #[tokio::test]
    async fn ring_light_round_trip() {
        let (c, _inputs) = start_device().await;
        let light = |s: Status| s.ring_light.into_option().unwrap();
        let before = light(status(&c).await);
        assert!(!before.on, "off when the satellite starts");
        assert_eq!((before.brightness, before.rgb), (100, 0xffffff));
        assert_eq!(before.effect, "Solid");
        assert_eq!(before.effects, ["Solid", "Pulse", "Flash"]);

        let set = async |req: SetRingLightRequest| {
            c.set_ring_light(req).await.map(|r| {
                light(
                    r.into_view()
                        .to_owned_message()
                        .status
                        .into_option()
                        .unwrap(),
                )
            })
        };
        let on = set(SetRingLightRequest {
            on: Some(true),
            rgb: Some(0x00_80_ff),
            brightness: Some(40),
            effect: Some("Pulse".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(on.on);
        assert_eq!(
            (on.rgb, on.brightness, on.effect.as_str()),
            (0x0080ff, 40, "Pulse")
        );

        let off = set(SetRingLightRequest {
            on: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(!off.on);
        assert_eq!(
            (off.rgb, off.brightness),
            (0x0080ff, 40),
            "unset fields stay"
        );

        for bad in [
            SetRingLightRequest {
                brightness: Some(101),
                ..Default::default()
            },
            SetRingLightRequest {
                rgb: Some(0x100_0000),
                ..Default::default()
            },
            SetRingLightRequest {
                effect: Some("Rainbow".into()),
                ..Default::default()
            },
        ] {
            let err = set(bad).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        }
    }

    #[tokio::test]
    async fn reply_volume_and_listening_direction_round_trip() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let before = settings(status(&c).await);
        assert_eq!(before.reply_volume, None, "replies follow the volume");
        assert!(before.listening_direction);

        let update = async |req: pinna_api::UpdateSettingsRequest| {
            c.update_settings(req).await.map(|r| {
                settings(
                    r.into_view()
                        .to_owned_message()
                        .status
                        .into_option()
                        .unwrap(),
                )
            })
        };
        // Stop following: the reply keeps the current volume.
        let pinned = update(pinna_api::UpdateSettingsRequest {
            reply_follows_volume: Some(false),
            listening_direction: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(pinned.reply_volume, Some(40));
        assert!(!pinned.listening_direction);

        let set = update(pinna_api::UpdateSettingsRequest {
            reply_volume: Some(25),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(set.reply_volume, Some(25));
        assert!(!set.listening_direction, "unset fields stay");

        // Turning following off again keeps the level it has.
        let kept = update(pinna_api::UpdateSettingsRequest {
            reply_follows_volume: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(kept.reply_volume, Some(25));

        for bad in [
            pinna_api::UpdateSettingsRequest {
                reply_volume: Some(101),
                ..Default::default()
            },
            pinna_api::UpdateSettingsRequest {
                reply_volume: Some(30),
                reply_follows_volume: Some(true),
                ..Default::default()
            },
        ] {
            let err = update(bad).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        }

        let follows = update(pinna_api::UpdateSettingsRequest {
            reply_follows_volume: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(follows.reply_volume, None);
    }

    #[tokio::test]
    async fn include_in_the_statistics_is_on_until_switched_off() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        assert!(settings(status(&c).await).include_in_statistics);

        let off = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                include_in_statistics: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(!settings(off.status.into_option().unwrap()).include_in_statistics);
        assert!(!settings(status(&c).await).include_in_statistics);
    }

    #[tokio::test]
    async fn group_messages_is_on_until_switched_off() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        assert!(settings(status(&c).await).group_messages);

        let off = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                group_messages: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(!settings(off.status.into_option().unwrap()).group_messages);
        assert!(!settings(status(&c).await).group_messages);
    }

    #[tokio::test]
    async fn calls_is_on_until_switched_off() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        assert!(settings(status(&c).await).calls);

        let off = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                calls: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(!settings(off.status.into_option().unwrap()).calls);
        assert!(!settings(status(&c).await).calls);
    }

    #[tokio::test]
    async fn install_updates_is_manual_with_a_window_from_three_to_five_until_set() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let set = async |req: pinna_api::UpdateSettingsRequest| c.update_settings(req).await;
        let s = settings(status(&c).await);
        assert_eq!(
            s.install_updates.as_known(),
            Some(pinna_api::InstallUpdates::INSTALL_UPDATES_MANUALLY)
        );
        assert_eq!(
            (
                s.install_window_start.as_str(),
                s.install_window_end.as_str()
            ),
            ("03:00", "05:00")
        );

        set(pinna_api::UpdateSettingsRequest {
            install_updates: Some(pinna_api::InstallUpdates::INSTALL_UPDATES_AUTOMATICALLY.into()),
            install_window_start: Some("23:00".into()),
            install_window_end: Some("01:00".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = settings(status(&c).await);
        assert_eq!(
            s.install_updates.as_known(),
            Some(pinna_api::InstallUpdates::INSTALL_UPDATES_AUTOMATICALLY)
        );
        assert_eq!(
            (
                s.install_window_start.as_str(),
                s.install_window_end.as_str()
            ),
            ("23:00", "01:00")
        );

        // One end alone changes that end; the result needs a length.
        set(pinna_api::UpdateSettingsRequest {
            install_window_end: Some("02:00".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let err = set(pinna_api::UpdateSettingsRequest {
            install_window_start: Some("02:00".into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        let message = err.message.unwrap_or_default();
        assert!(
            message.contains("02:00") && message.contains("Choose an end time"),
            "{message}"
        );
        // A swap is one request, and works.
        set(pinna_api::UpdateSettingsRequest {
            install_window_start: Some("02:00".into()),
            install_window_end: Some("23:00".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = settings(status(&c).await);
        assert_eq!(
            (
                s.install_window_start.as_str(),
                s.install_window_end.as_str()
            ),
            ("02:00", "23:00")
        );

        let err = set(pinna_api::UpdateSettingsRequest {
            install_window_start: Some("25:00".into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        assert!(err.message.unwrap_or_default().contains("HH:MM"));
        let err = set(pinna_api::UpdateSettingsRequest {
            install_updates: Some(pinna_api::InstallUpdates::INSTALL_UPDATES_UNSPECIFIED.into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
    }

    #[tokio::test]
    async fn the_action_gestures_are_set_shown_and_checked() {
        use pinna_api::{ActionGesture, ButtonAction as P};
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let gesture = |action: P, prompt: &str| {
            MessageField::some(ActionGesture {
                action: action.into(),
                prompt: prompt.into(),
                ..Default::default()
            })
        };
        let code = |r: Result<_, ConnectError>| r.unwrap_err().code;
        let s = settings(status(&c).await);
        assert_eq!(
            s.action_press.action.as_known(),
            Some(P::BUTTON_ACTION_REQUEST)
        );
        assert_eq!(
            s.action_double_press.action.as_known(),
            Some(P::BUTTON_ACTION_NOTHING)
        );
        assert_eq!(
            s.action_hold.action.as_known(),
            Some(P::BUTTON_ACTION_NOTHING)
        );

        c.update_settings(pinna_api::UpdateSettingsRequest {
            action_double_press: gesture(P::BUTTON_ACTION_PROMPT, " What's on today? "),
            action_hold: gesture(P::BUTTON_ACTION_SWITCH_MODE, ""),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = settings(status(&c).await);
        assert_eq!(
            s.action_double_press.action.as_known(),
            Some(P::BUTTON_ACTION_PROMPT)
        );
        assert_eq!(s.action_double_press.prompt, "What's on today?");
        assert_eq!(
            s.action_hold.action.as_known(),
            Some(P::BUTTON_ACTION_SWITCH_MODE)
        );

        // Another action keeps the question; an empty prompt keeps it too.
        c.update_settings(pinna_api::UpdateSettingsRequest {
            action_double_press: gesture(P::BUTTON_ACTION_NOTHING, ""),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = settings(status(&c).await);
        assert_eq!(
            s.action_double_press.action.as_known(),
            Some(P::BUTTON_ACTION_NOTHING)
        );
        assert_eq!(s.action_double_press.prompt, "What's on today?");

        let refused = async |req| code(c.update_settings(req).await);
        assert_eq!(
            refused(pinna_api::UpdateSettingsRequest {
                action_press: gesture(P::BUTTON_ACTION_UNSPECIFIED, ""),
                ..Default::default()
            })
            .await,
            connectrpc::ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(pinna_api::UpdateSettingsRequest {
                action_press: gesture(P::BUTTON_ACTION_SWITCH_MODE, ""),
                ..Default::default()
            })
            .await,
            connectrpc::ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(pinna_api::UpdateSettingsRequest {
                action_double_press: gesture(P::BUTTON_ACTION_BABY_MONITOR, ""),
                ..Default::default()
            })
            .await,
            connectrpc::ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(pinna_api::UpdateSettingsRequest {
                action_press: gesture(P::BUTTON_ACTION_PROMPT, &"x".repeat(1_001)),
                ..Default::default()
            })
            .await,
            connectrpc::ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(pinna_api::UpdateSettingsRequest {
                action_press: gesture(P::BUTTON_ACTION_PROMPT, ""),
                ..Default::default()
            })
            .await,
            connectrpc::ErrorCode::FailedPrecondition
        );
    }

    #[tokio::test]
    async fn the_wake_sound_tone_and_the_timer_alarm_sound_are_set_and_shown() {
        let (c, _inputs) = start_device().await;
        let settings = |s: Status| s.settings.into_option().unwrap();
        let set = async |req: pinna_api::UpdateSettingsRequest| c.update_settings(req).await;
        let s = settings(status(&c).await);
        assert_eq!(
            s.wake_sound_tone.as_known(),
            Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_SOFT)
        );
        assert_eq!(
            s.timer_alarm_sound.as_known(),
            Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BEEPS)
        );

        set(pinna_api::UpdateSettingsRequest {
            wake_sound_tone: Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_CLASSIC.into()),
            timer_alarm_sound: Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BELL.into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let s = settings(status(&c).await);
        assert_eq!(
            s.wake_sound_tone.as_known(),
            Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_CLASSIC)
        );
        assert_eq!(
            s.timer_alarm_sound.as_known(),
            Some(pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_BELL)
        );

        let err = set(pinna_api::UpdateSettingsRequest {
            wake_sound_tone: Some(pinna_api::WakeSoundTone::WAKE_SOUND_TONE_UNSPECIFIED.into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        let err = set(pinna_api::UpdateSettingsRequest {
            timer_alarm_sound: Some(
                pinna_api::TimerAlarmSound::TIMER_ALARM_SOUND_UNSPECIFIED.into(),
            ),
            ..Default::default()
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
    }

    #[tokio::test]
    async fn the_baby_monitor_sensitivity_is_medium_until_set_and_refuses_unspecified() {
        use pinna_api::BabyMonitorSensitivity as Proto;
        let (c, _inputs) = start_device().await;
        let sensitivity = async || {
            status(&c)
                .await
                .settings
                .into_option()
                .unwrap()
                .baby_monitor_sensitivity
                .as_known()
        };
        assert_eq!(
            sensitivity().await,
            Some(Proto::BABY_MONITOR_SENSITIVITY_MEDIUM)
        );
        c.update_settings(pinna_api::UpdateSettingsRequest {
            baby_monitor_sensitivity: Some(Proto::BABY_MONITOR_SENSITIVITY_HIGH.into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(
            sensitivity().await,
            Some(Proto::BABY_MONITOR_SENSITIVITY_HIGH)
        );
        let err = c
            .update_settings(pinna_api::UpdateSettingsRequest {
                baby_monitor_sensitivity: Some(Proto::BABY_MONITOR_SENSITIVITY_UNSPECIFIED.into()),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
    }

    #[tokio::test]
    async fn recent_wakes_carry_the_setting_that_wakes_on_them() {
        let (c, inputs) = start_device().await;
        let near = |score, reached_threshold| Input::NearMiss {
            score,
            reached_threshold,
        };
        inputs.send(near(0.48, false)).await.unwrap();
        inputs.send(near(0.6, true)).await.unwrap();
        inputs.send(near(0.3, false)).await.unwrap();
        inputs
            .send(Input::Wake {
                id: "alexa_v0.1".into(),
                score: 0.62,
                level: -30.0,
            })
            .await
            .unwrap();
        let wake = set_mute(&c, false).await.wake_word.into_option().unwrap();
        // The default sensitivity, 68.
        assert!((wake.threshold - 0.5508).abs() < 1e-4);
        let got: Vec<_> = wake
            .recent
            .iter()
            .map(|e| (e.woke, e.wakes_from, e.reached_threshold, e.phrase.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (false, Some(85), false, ""),
                (false, Some(57), true, ""),
                (false, None, false, ""),
                (true, Some(53), false, "Alexa"),
            ]
        );
        assert!(wake.recent.iter().all(|e| e.unix_ms > 1_700_000_000_000));

        // Only the last 20 are kept.
        for i in 0..30 {
            inputs
                .send(near(0.2 + i as f32 / 100.0, false))
                .await
                .unwrap();
        }
        let recent = set_mute(&c, false)
            .await
            .wake_word
            .into_option()
            .unwrap()
            .recent;
        assert_eq!(recent.len(), 20);
        assert!((recent[0].score - 0.3).abs() < 1e-6);
        assert!((recent[19].score - 0.49).abs() < 1e-6);
    }

    #[tokio::test]
    async fn calibration_tunes_the_sensitivity_from_the_buttons() {
        use pinna_hal::buttons::{Button, ButtonEvent};
        let (c, inputs) = start_device().await;
        let press = |b| Input::Button(ButtonEvent::Press(b));
        let calibration = |s: &Status| {
            s.wake_word
                .as_option()
                .unwrap()
                .calibration
                .as_option()
                .cloned()
        };
        let sensitivity = |s: &Status| s.settings.as_option().unwrap().wake_sensitivity;

        // Nothing to tune while the microphones are off.
        set_mute(&c, true).await;
        let err = c
            .start_calibration(StartCalibrationRequest::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        set_mute(&c, false).await;

        let s = c
            .start_calibration(StartCalibrationRequest::default())
            .await
            .unwrap()
            .into_view()
            .to_owned_message()
            .status
            .into_option()
            .unwrap();
        let cal = calibration(&s).unwrap();
        assert_eq!(cal.started_from, 68);
        assert!(cal.events.is_empty());

        // A near miss, then + : raise just enough to catch it.
        inputs
            .send(Input::NearMiss {
                score: 0.5,
                reached_threshold: false,
            })
            .await
            .unwrap();
        inputs.send(press(Button::VolumeUp)).await.unwrap();
        let s = set_mute(&c, false).await;
        assert_eq!(sensitivity(&s), 85);
        let cal = calibration(&s).unwrap();
        let last = cal.events.last().unwrap();
        assert_eq!(
            last.kind,
            CalibrationEventKind::CALIBRATION_EVENT_KIND_RAISED
        );
        assert_eq!((last.from, last.to), (68, 85));
        assert!((last.score.unwrap() - 0.5).abs() < 1e-6);

        // Action ends it; the setting stays.
        inputs.send(press(Button::Action)).await.unwrap();
        let s = set_mute(&c, false).await;
        assert!(calibration(&s).is_none());
        assert_eq!(sensitivity(&s), 85);

        // A fresh calibration: a wake, then − lowers to ignore it. The wake
        // starts no request.
        c.start_calibration(StartCalibrationRequest::default())
            .await
            .unwrap();
        inputs
            .send(Input::Wake {
                id: "alexa_v0.1".into(),
                score: 0.62,
                level: -30.0,
            })
            .await
            .unwrap();
        inputs.send(press(Button::VolumeDown)).await.unwrap();
        let s = set_mute(&c, false).await;
        assert_eq!(sensitivity(&s), 49);
        assert_eq!(s.phase, Phase::PHASE_IDLE);
        let cal = calibration(&s).unwrap();
        let last = cal.events.last().unwrap();
        assert_eq!(
            last.kind,
            CalibrationEventKind::CALIBRATION_EVENT_KIND_LOWERED
        );
        assert_eq!((last.from, last.to), (85, 49));
        c.stop_calibration(StopCalibrationRequest::default())
            .await
            .unwrap();
        assert!(calibration(&set_mute(&c, false).await).is_none());

        // The Home Assistant switch starts and stops it; the wake word being
        // off refuses a start.
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "wake_word_calibration".into(),
                on: true,
            }))
            .await
            .unwrap();
        assert!(calibration(&set_mute(&c, false).await).is_some());
        c.stop_calibration(StopCalibrationRequest::default())
            .await
            .unwrap();
        assert!(calibration(&set_mute(&c, false).await).is_none());
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "wake_word".into(),
                on: false,
            }))
            .await
            .unwrap();
        let err = c
            .start_calibration(StartCalibrationRequest::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
    }

    #[tokio::test]
    async fn watch_ring_streams_the_latest_frame_at_most_25_a_second() {
        let info = Info {
            version: "0.1.0".into(),
            mac: String::new(),
            time_zones: Arc::new(vec!["UTC".into()]),
            audio_backend: "none".into(),
            led_backend: "none".into(),
            model: "echo-dot-2".into(),
            virtual_device: false,
            last_boot: boot::LastBoot::cold(),
            key_from_image: false,
        };
        let (_status_tx, status_rx) = watch::channel(Snapshot::default());
        let (in_tx, _in_rx) = mpsc::channel(1);
        let (ring_tx, ring_rx) = watch::channel([Rgb::OFF; RING_PIXELS]);
        let api = DeviceApi::new(info, status_rx, in_tx).with_ring(ring_rx);
        let addr = start(Arc::new(api), "127.0.0.1:0").await.unwrap();
        let config = ClientConfig::new(format!("http://{addr}").parse().unwrap());
        let c = Client::new(HttpClient::plaintext(), config);

        let mut stream = c.watch_ring(WatchRingRequest::default()).await.unwrap();
        let mut next = async || {
            tokio::time::timeout(
                Duration::from_secs(5),
                stream.message::<WatchRingResponse>(),
            )
            .await
            .expect("no frame")
            .unwrap()
            .expect("stream ended")
            .to_owned_message()
            .frame
        };
        // The current frame first: 12 pixels, 3 bytes each.
        assert_eq!(next().await, vec![0; RING_PIXELS * 3]);

        // Frames faster than the interval: the latest one wins.
        let lit = |r: u8| {
            let mut f = [Rgb::OFF; RING_PIXELS];
            f[0] = Rgb::new(r, 0x80, 0xff);
            f
        };
        let started = Instant::now();
        for r in 1..=10 {
            ring_tx.send_replace(lit(r));
        }
        let frame = next().await;
        assert_eq!(&frame[..3], &[10, 0x80, 0xff]);
        assert_eq!(&frame[3..], &[0; (RING_PIXELS - 1) * 3]);
        assert!(
            started.elapsed() >= RING_INTERVAL / 2,
            "{:?}",
            started.elapsed()
        );

        // Only changes are sent.
        ring_tx.send_replace(lit(10));
        ring_tx.send_replace(lit(11));
        assert_eq!(next().await[0], 11);
    }

    #[test]
    fn render_reports_a_ringing_alarm() {
        let info = Info {
            version: "0.1.0".into(),
            mac: String::new(),
            time_zones: Arc::new(vec!["UTC".into()]),
            audio_backend: "none".into(),
            led_backend: "none".into(),
            model: "echo-dot-2".into(),
            virtual_device: false,
            last_boot: boot::LastBoot::cold(),
            key_from_image: false,
        };
        let mut snap = Snapshot::default();
        assert!(!render(&info, Instant::now(), &snap, None).alarm_ringing);
        snap.alarm_ringing = true;
        assert!(render(&info, Instant::now(), &snap, None).alarm_ringing);
        assert!(!render(&info, Instant::now(), &snap, None).led_test);
        snap.led_test = true;
        assert!(render(&info, Instant::now(), &snap, None).led_test);
    }

    /// The Overview shows the next reminder only in standalone mode, where
    /// reminders ring (ADR 0047).
    #[test]
    fn render_shows_the_next_reminder_in_standalone_mode_only() {
        use crate::people::notes::{EVERYONE, Source};
        use crate::reminders::{NewReminder, Repeat};
        let dir = tempfile::tempdir().unwrap();
        let people = crate::people::People::open(
            &crate::people::Paths::beside(&dir.path().join("settings.toml")),
            std::path::PathBuf::new(),
        );
        let store = Reminders::open(
            &dir.path().join("reminders.toml"),
            &dir.path().join("reminders"),
            people,
        );
        let tomorrow = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date()
            .tomorrow()
            .unwrap();
        let alarm = store
            .add(
                NewReminder {
                    list: EVERYONE.into(),
                    at: tomorrow.at(7, 0, 0, 0),
                    repeat: Repeat::Once,
                    text: None,
                    audio: None,
                    source: Source::Dashboard,
                },
                &jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC),
            )
            .unwrap();
        let info = Info {
            version: "0.1.0".into(),
            mac: String::new(),
            time_zones: Arc::new(vec!["UTC".into()]),
            audio_backend: "none".into(),
            led_backend: "none".into(),
            model: "echo-dot-2".into(),
            virtual_device: false,
            last_boot: boot::LastBoot::cold(),
            key_from_image: false,
        };
        let mut snap = Snapshot {
            mode: crate::settings::Mode::Standalone,
            ..Snapshot::default()
        };
        let next = render(&info, Instant::now(), &snap, Some(&store)).next_reminder;
        let next = next.as_option().expect("the next reminder");
        assert_eq!(next.id, alarm.id);
        assert!(next.alarm);
        snap.mode = crate::settings::Mode::HomeAssistant;
        let status = render(&info, Instant::now(), &snap, Some(&store));
        assert!(status.next_reminder.as_option().is_none());
        assert_eq!(status.missed_reminders, 0);
    }

    #[tokio::test]
    async fn airplay_stays_off_without_a_stream_socket() {
        let (c, inputs) = start_device().await;
        let airplay = |s: &Status| s.settings.as_option().unwrap().airplay;
        assert!(!airplay(&status(&c).await), "off by default");
        let state = status(&c).await.airplay.as_option().unwrap().state;
        assert_eq!(
            state,
            buffa::EnumValue::Known(pinna_api::AirPlayState::AIRPLAY_STATE_UNAVAILABLE)
        );
        let err = c
            .update_settings(UpdateSettingsRequest {
                airplay: Some(true),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "airplay".into(),
                on: true,
            }))
            .await
            .unwrap();
        // Off from the dashboard is always fine, and orders after the switch.
        c.update_settings(UpdateSettingsRequest {
            airplay: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(!airplay(&status(&c).await));
    }

    #[tokio::test]
    async fn sendspin_stays_off_without_a_speaker() {
        let (c, inputs) = start_device().await;
        let on = |s: &Status| s.settings.as_option().unwrap().sendspin;
        let st = status(&c).await;
        assert!(!on(&st), "off by default");
        assert_eq!(
            st.sendspin.as_option().unwrap().state,
            buffa::EnumValue::Known(pinna_api::SendspinState::SENDSPIN_STATE_UNAVAILABLE)
        );
        let err = c
            .update_settings(UpdateSettingsRequest {
                sendspin: Some(true),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "sendspin".into(),
                on: true,
            }))
            .await
            .unwrap();
        // Off from the dashboard is always fine, and orders after the switch.
        c.update_settings(UpdateSettingsRequest {
            sendspin: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(!on(&status(&c).await));
    }

    /// The real player, on loopback: the dashboard switches it on, Status
    /// follows it, a rename re-publishes its record, and Home Assistant's
    /// switch turns it off (ADR 0027 §2).
    #[tokio::test]
    async fn sendspin_switches_on_and_follows_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let speaker = pinna_audio::Speaker::new(pinna_audio::SpeakerConfig::new(
            pinna_audio::Backend::WavFile(dir.path().join("out.wav")),
        ));
        let record = dir.path().join("dnssd/pinna-sendspin.dnssd");
        let mut setup = crate::sendspin::Setup::new(
            Some(speaker),
            false,
            dir.path().join("sendspin.toml"),
            crate::sendspin::device_info(Some(pinna_hal::board::Model::EchoDot2), None),
        );
        setup.listen = vec![SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))];
        setup.mdns = crate::sendspin::Mdns {
            file: record.clone(),
            resolved: false,
        };
        let (c, inputs) = start_device_inner(
            Updater::new(UpdaterPaths::default()),
            None,
            None,
            None,
            Some(setup),
        )
        .await;
        let player = |s: &Status| s.sendspin.as_option().unwrap().clone();
        async fn until(c: &Client, what: impl Fn(&Status) -> bool) -> Status {
            for _ in 0..250 {
                let s = status(c).await;
                if what(&s) {
                    return s;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("timed out; the status is {:?}", status(c).await.sendspin);
        }
        let state = |s: &Status, want| {
            s.sendspin.as_option().unwrap().state == buffa::EnumValue::Known(want)
        };
        use pinna_api::SendspinState as S;
        let st = until(&c, |s| state(s, S::SENDSPIN_STATE_OFF)).await;
        assert!(!st.settings.as_option().unwrap().sendspin);

        c.update_settings(UpdateSettingsRequest {
            sendspin: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
        let st = until(&c, |s| state(s, S::SENDSPIN_STATE_READY)).await;
        assert!(st.settings.as_option().unwrap().sendspin);
        assert_eq!(player(&st).name, "Echo Dot aabbcc");
        assert!(player(&st).reason.is_empty());
        let text = std::fs::read_to_string(&record).unwrap();
        assert!(text.contains("\nName=Echo Dot aabbcc\n"), "{text}");

        c.update_settings(UpdateSettingsRequest {
            friendly_name: Some("Kitchen".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        until(&c, |s| player(s).name == "Kitchen").await;
        let text = std::fs::read_to_string(&record).unwrap();
        assert!(text.contains("\nName=Kitchen\n"), "{text}");

        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "sendspin".into(),
                on: false,
            }))
            .await
            .unwrap();
        let st = until(&c, |s| state(s, S::SENDSPIN_STATE_OFF)).await;
        assert!(!st.settings.as_option().unwrap().sendspin);
        assert!(!record.exists(), "the record is withdrawn");
    }

    #[tokio::test]
    async fn bluetooth_stays_off_without_a_controller() {
        let (c, inputs) = start_device().await;
        let on = |s: &Status| s.settings.as_option().unwrap().bluetooth;
        let st = status(&c).await;
        assert!(!on(&st), "off by default");
        assert_eq!(
            st.bluetooth.as_option().unwrap().state,
            buffa::EnumValue::Known(pinna_api::BluetoothState::BLUETOOTH_STATE_UNAVAILABLE)
        );
        let err = c
            .update_settings(UpdateSettingsRequest {
                bluetooth: Some(true),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        inputs
            .send(Input::Ha(HaCommand::Switch {
                object_id: "bluetooth".into(),
                on: true,
            }))
            .await
            .unwrap();
        let err = c
            .start_bluetooth_pairing(pinna_api::StartBluetoothPairingRequest::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        let err = c
            .forget_bluetooth_device(pinna_api::ForgetBluetoothDeviceRequest {
                address: "../../x".into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        let st = status(&c).await;
        assert!(!on(&st));
        assert_eq!(st.bluetooth.as_option().unwrap().pairing_until_ms, 0);
    }

    #[test]
    fn stream_volume_only_from_the_device() {
        for local in ["127.0.0.1:1", "[::1]:1", "[::ffff:127.0.0.1]:1"] {
            assert!(from_device(Some(local.parse().unwrap())), "{local}");
        }
        assert!(!from_device(Some("192.168.1.5:1".parse().unwrap())));
        assert!(!from_device(None));
    }

    #[tokio::test]
    async fn home_assistant_sets_the_stream_volume_while_a_stream_plays() {
        let (c, inputs) = start_device().await;
        let stream_volume = |percent| pinna_api::SetStreamVolumeRequest {
            percent,
            ..Default::default()
        };
        let ha_volume = |v| {
            Input::Ha(HaCommand::MediaPlayer {
                command: None,
                volume: Some(v),
                media_url: None,
                announcement: false,
            })
        };
        let err = c.set_stream_volume(stream_volume(101)).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        c.set_stream_volume(stream_volume(30)).await.unwrap();
        assert_eq!(status(&c).await.volume, 40, "the speaker volume stays");

        let playing = pinna_audio::MediaState {
            phase: pinna_audio::MediaPhase::Playing,
            url: Some(pinna_audio::STREAM_URL.into()),
            ..Default::default()
        };
        inputs.send(Input::Media(playing)).await.unwrap();
        inputs.send(ha_volume(0.6)).await.unwrap();
        // Inputs are handled in order: this answer comes after both.
        c.set_stream_volume(stream_volume(60)).await.unwrap();
        assert_eq!(status(&c).await.volume, 40, "went to the stream instead");

        inputs
            .send(Input::Media(pinna_audio::MediaState::default()))
            .await
            .unwrap();
        inputs.send(ha_volume(0.6)).await.unwrap();
        c.set_stream_volume(stream_volume(60)).await.unwrap();
        assert_eq!(status(&c).await.volume, 60, "no stream: the speaker volume");
    }

    #[tokio::test]
    async fn stream_metadata_takes_a_source_name() {
        let (c, _inputs) = start_device().await;
        let request = |source: &str| SetStreamMetadataRequest {
            source: source.into(),
            title: "Song".into(),
            ..Default::default()
        };
        for bad in ["", "AirPlay", "air play", "a-name-longer-than16"] {
            let err = c.set_stream_metadata(request(bad)).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument, "{bad:?}");
        }
        c.set_stream_metadata(request("bluetooth")).await.unwrap();
    }

    #[tokio::test]
    async fn media_reports_the_lane_and_refuses_without_a_speaker() {
        let (c, inputs) = start_device().await;
        let media = |s: Status| s.media.into_option().unwrap();
        let idle = media(status(&c).await);
        assert_eq!(idle.state.as_known(), Some(MediaState::MEDIA_STATE_IDLE));
        assert!(!idle.available, "no speaker in these tests");

        let lane = |state: pinna_audio::MediaState| inputs.send(Input::Media(state));
        lane(pinna_audio::MediaState {
            phase: pinna_audio::MediaPhase::Paused,
            url: Some("http://radio.example/live.mp3".into()),
            muted: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let paused = media(status(&c).await);
        assert_eq!(
            paused.state.as_known(),
            Some(MediaState::MEDIA_STATE_PAUSED)
        );
        assert_eq!(paused.url, "http://radio.example/live.mp3");
        assert!(paused.muted && !paused.stream);

        // A stream has no URL to show; a failure stays until the next play.
        lane(pinna_audio::MediaState {
            phase: pinna_audio::MediaPhase::Playing,
            url: Some(pinna_audio::STREAM_URL.into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let stream = media(status(&c).await);
        assert!(stream.stream && stream.url.is_empty());
        // What plays, as the lane names it, and the stream's source.
        lane(pinna_audio::MediaState {
            phase: pinna_audio::MediaPhase::Playing,
            url: Some(pinna_audio::STREAM_URL.into()),
            track: pinna_audio::Track {
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                station: "Station".into(),
            },
            source: "airplay".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let named = media(status(&c).await);
        assert_eq!(
            [
                named.title,
                named.artist,
                named.album,
                named.station,
                named.source
            ],
            ["Song", "Artist", "Album", "Station", "airplay"]
        );
        // While a stream plays, the media player's volume is the stream's own.
        c.set_stream_volume(pinna_api::SetStreamVolumeRequest {
            percent: 30,
            ..Default::default()
        })
        .await
        .unwrap();
        let s = status(&c).await;
        assert_eq!((s.media.volume, s.volume), (30, 40));
        lane(pinna_audio::MediaState {
            error: Some("unsupported format".into()),
            error_url: Some("http://radio.example/gone.aac".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let failed = media(status(&c).await);
        assert_eq!(failed.state.as_known(), Some(MediaState::MEDIA_STATE_IDLE));
        assert_eq!(
            (
                failed.error.as_str(),
                failed.error_url.as_str(),
                failed.url.as_str()
            ),
            ("unsupported format", "http://radio.example/gone.aac", "")
        );
        // A play that fails to open leaves what played before playing.
        lane(pinna_audio::MediaState {
            phase: pinna_audio::MediaPhase::Playing,
            url: Some("http://radio.example/live.mp3".into()),
            error: Some("HTTP 404 Not Found".into()),
            error_url: Some("http://radio.example/gone.mp3".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        let both = media(status(&c).await);
        assert_eq!(both.state.as_known(), Some(MediaState::MEDIA_STATE_PLAYING));
        assert_eq!(
            (both.url.as_str(), both.error_url.as_str()),
            (
                "http://radio.example/live.mp3",
                "http://radio.example/gone.mp3"
            )
        );
        assert_eq!(failed.volume, 40, "no stream: the speaker volume");

        let play = |url: &str| PlayMediaRequest {
            url: url.into(),
            ..Default::default()
        };
        let control = |command| ControlMediaRequest {
            command: buffa::EnumValue::Known(command),
            ..Default::default()
        };
        for url in [
            "file:///etc/passwd",
            "/var/lib/pinna/x.mp3",
            "ftp://x/y.mp3",
        ] {
            let err = c.play_media(play(url)).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument, "{url}");
        }
        let long = format!("http://x.example/{}", "a".repeat(2048));
        let err = c.play_media(play(&long)).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        let err = c
            .control_media(control(MediaCommand::MEDIA_COMMAND_UNSPECIFIED))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        let err = c
            .control_media(ControlMediaRequest {
                volume: Some(101),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        // A volume alone is a valid request; without a speaker it is refused.
        let err = c
            .control_media(ControlMediaRequest {
                volume: Some(20),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);

        let err = c
            .play_media(play("https://radio.example/live.mp3"))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        let err = c
            .control_media(control(MediaCommand::MEDIA_COMMAND_PAUSE))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
    }

    #[tokio::test]
    async fn watch_status_streams_changes() {
        let (c, _inputs) = start_device().await;
        let mut stream = c.watch_status(WatchStatusRequest::default()).await.unwrap();
        let first = next(&mut stream).await;
        assert_eq!(first.volume, 40);

        c.set_volume(pinna_api::SetVolumeRequest {
            percent: 12,
            ..Default::default()
        })
        .await
        .unwrap();
        let changed = next(&mut stream).await;
        assert_eq!(changed.volume, 12);
    }

    /// An updater over a temp dir with a fake `pinnactl` that runs `body`.
    struct Rig {
        dir: std::path::PathBuf,
        paths: UpdaterPaths,
    }

    impl Rig {
        fn new(name: &str, body: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir =
                std::env::temp_dir().join(format!("pinnad-upd-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["run", "parts"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            let script = dir.join("pinnactl");
            std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let paths = UpdaterPaths {
                misc: dir.join("misc"),
                parts: pinna_bootctl::storage::Parts::in_dir(dir.join("parts")),
                run_dir: dir.join("run"),
                pinnactl: script,
                reboot: vec!["true".into()],
                reset_mark: dir.join("factory-reset"),
                key: slot_key().verifying_key(),
                overlay: dir.join("pinna-dev"),
                check_minute: dir.join("update-check"),
                restart_mark: dir.join("run/update-restart"),
                clock: crate::updates::Clock::Fixed(true),
                development_build: false,
            };
            Self { dir, paths }
        }

        /// Booted from `booted`, with `state` in misc and version `b_version`
        /// sealed into slot b (signed with `key`).
        fn slots(&self, booted: &str, state: Record, b_version: &str, key: &SigningKey) {
            std::fs::write(self.paths.run_dir.join("boot-slot"), format!("{booted}\n")).unwrap();
            std::fs::write(self.paths.run_dir.join("boot-version"), "1.0\n").unwrap();
            std::fs::write(&self.paths.misc, vec![0u8; 0x80000]).unwrap();
            pinna_bootctl::bcb::write(&self.paths.misc, &state).unwrap();
            let b = self.paths.parts.path("system_b");
            std::fs::write(b, sealed(b_version, key)).unwrap();
        }

        fn state(&self) -> Option<Record> {
            pinna_bootctl::bcb::read(&self.paths.misc).unwrap()
        }

        fn reboot_reason(&self) -> Option<String> {
            std::fs::read_to_string(self.paths.run_dir.join("reboot-reason"))
                .ok()
                .map(|r| r.trim().to_owned())
        }

        fn updater(&self) -> Updater {
            Updater::new(self.paths.clone())
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    use pinna_bootctl::bcb::Record;
    use pinna_bootctl::slot::Slot;
    use pinna_image::keys::SigningKey;

    fn slot_key() -> SigningKey {
        SigningKey::from_bytes(&[42; 32])
    }

    /// A signed slot image: a small erofs-shaped root, footer and hash tree.
    fn sealed(version: &str, key: &SigningKey) -> Vec<u8> {
        let blocks = 16u32;
        let mut img = vec![0u8; blocks as usize * 4096];
        img[1024..1028].copy_from_slice(&0xE0F5_E1E2u32.to_le_bytes());
        img[1024 + 12] = 12;
        img[1024 + 36..1024 + 40].copy_from_slice(&blocks.to_le_bytes());
        let mut out = Vec::new();
        pinna_image::seal(&img[..], version, [7; 32], key, &mut out).unwrap();
        out
    }

    /// The record that boots `active` next: `(attempts left, good)` per
    /// slot, the active one at priority 15, the other at 14.
    fn st(active: Slot, a: (u8, bool), b: (u8, bool)) -> Record {
        use pinna_bootctl::bcb::SlotMeta;
        let meta = |(attempts, good): (u8, bool), priority| {
            if good {
                SlotMeta {
                    priority,
                    tries: 0,
                    good: true,
                }
            } else if attempts > 0 {
                SlotMeta {
                    priority,
                    tries: attempts + 1,
                    good: false,
                }
            } else {
                SlotMeta::EMPTY
            }
        };
        let (mine, other) = if active == Slot::A { (a, b) } else { (b, a) };
        let mut r = Record {
            slots: [SlotMeta::EMPTY; 2],
        };
        r.set(active, meta(mine, 15));
        r.set(active.other(), meta(other, 14));
        r
    }

    fn slot_request(slot: &str) -> SetActiveSlotRequest {
        SetActiveSlotRequest {
            slot: slot.into(),
            ..Default::default()
        }
    }

    async fn updates(c: &Client) -> GetUpdatesResponse {
        c.get_updates(GetUpdatesRequest::default())
            .await
            .unwrap()
            .into_view()
            .to_owned_message()
    }

    fn install_request(manifest: &str) -> InstallUpdateRequest {
        InstallUpdateRequest {
            manifest: manifest.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn wifi_scan_and_a_streamed_join() {
        use crate::wifi::fake::{Fake, Outcome};
        use pinna_api::JoinStage;
        let fake = Fake::start(Outcome::Joins);
        let wifi = crate::wifi::Wifi::with_timeouts(
            fake.paths(),
            Duration::from_secs(3),
            Duration::from_secs(60),
        );
        let (c, _inputs) = start_device_inner(
            Updater::new(UpdaterPaths::default()),
            Some(wifi),
            None,
            None,
            None,
        )
        .await;

        let scan = c.scan_wifi(ScanWifiRequest::default()).await.unwrap();
        let names: Vec<String> = scan
            .into_view()
            .to_owned_message()
            .networks
            .into_iter()
            .map(|n| n.ssid)
            .collect();
        assert_eq!(names, ["Work", "Home", "Café", "Neighbour"]);

        let join = |pass: &str| JoinWifiRequest {
            ssid: "Café".into(),
            security: pinna_api::WifiSecurity::WIFI_SECURITY_WPA_PSK.into(),
            passphrase: pass.into(),
            ..Default::default()
        };
        // Checked before anything reaches wpa_supplicant; a streaming call
        // reports it on the stream.
        let err = match c.join_wifi(join("short")).await {
            Err(e) => e,
            Ok(mut s) => s
                .message::<JoinWifiResponse>()
                .await
                .map(|_| ())
                .expect_err("refused"),
        };
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);

        let mut stream = c.join_wifi(join("long enough")).await.unwrap();
        let mut stages = Vec::new();
        while let Some(m) = tokio::time::timeout(
            Duration::from_secs(10),
            stream.message::<JoinWifiResponse>(),
        )
        .await
        .expect("JoinWifi stalled")
        .unwrap()
        {
            stages.push(m.to_owned_message().stage.as_known().unwrap());
        }
        assert_eq!(
            stages,
            [
                JoinStage::JOIN_STAGE_CONNECTING,
                JoinStage::JOIN_STAGE_ADDRESS,
                JoinStage::JOIN_STAGE_TRIAL
            ]
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        let list = c.list_wifi(ListWifiRequest::default()).await.unwrap();
        let list = list.into_view().to_owned_message();
        assert!(!list.joining);
        assert_eq!(list.trial.as_option().unwrap().ssid, "Café");
        let kept = c
            .keep_wifi(KeepWifiRequest {
                keep: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let kept = kept
            .into_view()
            .to_owned_message()
            .result
            .into_option()
            .unwrap();
        assert_eq!(kept.stage.as_known(), Some(JoinStage::JOIN_STAGE_JOINED));
    }

    /// Every message of a WatchInstall until it ends.
    async fn watch_install_all(c: &Client) -> Vec<WatchInstallResponse> {
        let mut stream = c
            .watch_install(WatchInstallRequest::default())
            .await
            .unwrap();
        let mut out = Vec::new();
        while let Some(m) = tokio::time::timeout(
            Duration::from_secs(10),
            stream.message::<WatchInstallResponse>(),
        )
        .await
        .expect("WatchInstall stalled")
        .unwrap()
        {
            out.push(m.to_owned_message());
        }
        out
    }

    async fn wait_until_idle(c: &Client) -> GetUpdatesResponse {
        for _ in 0..100 {
            let u = updates(c).await;
            if !u.installing {
                return u;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the install did not finish");
    }

    #[tokio::test]
    async fn get_updates_without_pinna_init_is_unavailable() {
        let rig = Rig::new("noinit", "");
        let (c, _) = start_device_with(rig.updater()).await;
        let u = updates(&c).await;
        assert!(!u.available);
        assert!(
            u.unavailable_reason.contains("pinna-init"),
            "{}",
            u.unavailable_reason
        );
        assert_eq!(u.suggested_manifest, "http://127.0.0.1:8000/manifest.json");
    }

    #[tokio::test]
    async fn get_updates_reads_the_slots() {
        let rig = Rig::new("slots", "");
        std::fs::write(rig.paths.run_dir.join("boot-slot"), "a\n").unwrap();
        std::fs::write(rig.paths.run_dir.join("boot-version"), "1.2.3\n").unwrap();
        std::fs::write(&rig.paths.misc, vec![0u8; 0x40000 + 512]).unwrap();
        let (c, _) = start_device_with(rig.updater()).await;
        let u = updates(&c).await;
        assert!(u.available, "{}", u.unavailable_reason);
        assert_eq!(u.booted_version, "1.2.3");
        assert_eq!(u.slots.len(), 2);
        let (a, b) = (&u.slots[0], &u.slots[1]);
        assert_eq!((a.name.as_str(), a.state.as_str()), ("a", "good"));
        assert!(a.booted && a.active && a.version.is_empty());
        assert_eq!((b.name.as_str(), b.state.as_str()), ("b", "unbootable"));
        assert!(!b.booted && !b.active && b.version.is_empty());
        assert!(!u.installing && u.last_install.as_option().is_none());
    }

    #[tokio::test]
    async fn install_streams_progress_and_records_the_result() {
        let rig = Rig::new("ok", "echo one; echo two >&2; echo three; exit 0");
        let (c, _) = start_device_with(rig.updater()).await;
        // Nothing has run yet.
        assert!(watch_install_all(&c).await.is_empty());

        c.install_update(install_request("http://10.0.0.2:8000/manifest.json"))
            .await
            .unwrap();
        let msgs = watch_install_all(&c).await;
        let last = msgs.last().unwrap();
        assert!(last.done && last.ok);
        let mut lines: Vec<_> = msgs
            .iter()
            .filter(|m| !m.done)
            .map(|m| m.line.as_str())
            .collect();
        lines.sort_unstable();
        assert_eq!(lines, ["one", "three", "two"]);

        let u = wait_until_idle(&c).await;
        let r = u.last_install.as_option().unwrap();
        assert!(r.ok);
        assert_eq!(r.manifest, "http://10.0.0.2:8000/manifest.json");
        assert!(r.finished_unix_ms > 0);

        // A watcher that comes late gets the history and the result.
        let msgs = watch_install_all(&c).await;
        assert_eq!(msgs.len(), 4);
        assert!(msgs[3].done && msgs[3].ok);
    }

    #[tokio::test]
    async fn failed_install_reports_its_last_line() {
        let rig = Rig::new("fail", "echo working; echo boom; exit 1");
        let (c, _) = start_device_with(rig.updater()).await;
        c.install_update(install_request("https://example.org/manifest.json"))
            .await
            .unwrap();
        let msgs = watch_install_all(&c).await;
        let last = msgs.last().unwrap();
        assert!(last.done && !last.ok);
        let u = wait_until_idle(&c).await;
        let r = u.last_install.as_option().unwrap();
        assert!(!r.ok);
        assert_eq!(r.last_line, "boom");
    }

    #[tokio::test]
    async fn second_install_is_refused_while_one_runs() {
        let rig = Rig::new("busy", "echo start; sleep 1; echo end");
        let (c, _) = start_device_with(rig.updater()).await;
        c.install_update(install_request("http://h/m.json"))
            .await
            .unwrap();
        assert!(updates(&c).await.installing);
        let err = c
            .install_update(install_request("http://h/m.json"))
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert!(
            !wait_until_idle(&c)
                .await
                .last_install
                .as_option()
                .unwrap()
                .last_line
                .is_empty()
        );
    }

    #[tokio::test]
    async fn install_rejects_other_schemes() {
        let rig = Rig::new("scheme", "exit 0");
        let (c, _) = start_device_with(rig.updater()).await;
        for bad in ["file:///x", "ftp://h/m.json", "not a url"] {
            let err = c.install_update(install_request(bad)).await.unwrap_err();
            assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument, "{bad}");
        }
        // No manifest: the release a check found, and there is none yet.
        let err = c.install_update(install_request("")).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
    }

    #[tokio::test]
    async fn install_goes_on_when_the_watcher_leaves() {
        let rig = Rig::new("leave", "echo start; sleep 1; echo end");
        let (c, _) = start_device_with(rig.updater()).await;
        c.install_update(install_request("http://h/m.json"))
            .await
            .unwrap();
        let mut stream = c
            .watch_install(WatchInstallRequest::default())
            .await
            .unwrap();
        let first = stream
            .message::<WatchInstallResponse>()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.line(), "start");
        drop(stream);
        let u = wait_until_idle(&c).await;
        let r = u.last_install.as_option().unwrap();
        assert!(r.ok);
        assert_eq!(r.last_line, "end");
    }

    #[tokio::test]
    async fn factory_reset_needs_the_name_typed() {
        let rig = Rig::new("reset", "");
        let (c, _) = start_device_with(rig.updater()).await;
        let reset = async |name: &str| {
            c.factory_reset(pinna_api::FactoryResetRequest {
                name: name.into(),
                ..Default::default()
            })
            .await
        };
        let err = reset("").await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::InvalidArgument);
        assert!(err.message.unwrap_or_default().contains("Echo Dot aabbcc"));
        assert!(reset("Kitchen").await.is_err());
        assert!(!rig.paths.reset_mark.exists());
        // The name Home Assistant shows, or the node name, in any case.
        reset("  echo dot AABBCC ").await.unwrap();
        assert!(rig.paths.reset_mark.exists());
        std::fs::remove_file(&rig.paths.reset_mark).unwrap();
        reset("pinna-test").await.unwrap();
        assert!(rig.paths.reset_mark.exists());
        let reason = std::fs::read_to_string(rig.paths.run_dir.join("reboot-reason")).unwrap();
        assert_eq!(reason.trim(), "factory-reset");
    }

    /// A `pinnactl` whose check finds `version` on the channel and whose
    /// install prints its arguments.
    fn release_rig(name: &str, version: &str) -> Rig {
        release_rig_with(name, version, "null", r#"echo "args: $*""#)
    }

    /// [`release_rig`] with the check's `blocked` and the install's script.
    fn release_rig_with(name: &str, version: &str, blocked: &str, install: &str) -> Rig {
        let rig = Rig::new(
            name,
            &format!(
                r#"if [ "$2" = --check ]; then echo '{{"ok":true,"url":"https://u/v1/releases/v{version}/manifest.json","manifest":{{"version":"{version}","channel":"stable","summary":"S.","notes_url":"https://n"}},"blocked":{blocked}}}'; else {install}; fi"#
            ),
        );
        rig.slots("a", st(Slot::A, (0, true), (0, true)), "0.9.0", &slot_key());
        std::fs::write(rig.paths.run_dir.join("boot-version"), "1.0.0\n").unwrap();
        rig
    }

    /// Only the daily check names the hardware (ADR 0039), and only while
    /// "Include in the statistics" is on.
    #[tokio::test]
    async fn only_the_daily_check_is_counted() {
        let rig = Rig::new(
            "counted",
            r#"echo "$*" >> "$(dirname "$0")/calls"
echo '{"ok":false,"kind":"no_answer","message":"m","status":null,"detail":""}'"#,
        );
        let updater = rig.updater();
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        let calls = || std::fs::read_to_string(rig.dir.join("calls")).unwrap();
        let url = "https://updates.getpinna.dev/v1/channels/stable";
        let plain = format!("update --check -- {url}\n");
        let counted = format!("update --check --count -- {url}\n");

        updater.check().await.unwrap();
        updater.scheduled_check(false).await.unwrap();
        assert_eq!(calls(), plain.repeat(2));
        updater.scheduled_check(true).await.unwrap();
        assert_eq!(calls(), format!("{}{counted}", plain.repeat(2)));

        updater.set_counting(false);
        updater.scheduled_check(true).await.unwrap();
        assert_eq!(calls(), format!("{}{counted}{plain}", plain.repeat(2)));

        // A developer's own update address never gets the codename.
        updater.set_counting(true);
        let own = "https://own.example/manifest.json";
        updater.init_source(Source::Manifest(own.into()));
        updater.scheduled_check(true).await.unwrap();
        assert!(calls().ends_with(&format!("update --check -- {own}\n")));
    }

    #[tokio::test]
    async fn a_check_finds_a_release_and_install_takes_exactly_it() {
        let rig = release_rig("release", "2.0.0");
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        let (c, _) = start_device_with(updater.clone()).await;
        c.check_for_updates(CheckForUpdatesRequest::default())
            .await
            .unwrap();
        let u = updates(&c).await;
        let check = u.check.as_option().unwrap();
        assert!(check.error.is_empty() && check.finished_unix_ms > 0);
        let r = u.release.as_option().unwrap();
        assert_eq!((r.version.as_str(), r.summary.as_str()), ("2.0.0", "S."));
        assert_eq!(
            r.action.as_known(),
            Some(pinna_api::ReleaseAction::RELEASE_ACTION_INSTALL)
        );

        // Not the version the page showed: refused.
        let err = c
            .install_update(InstallUpdateRequest {
                version: "2.0.1".into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert!(err.message.unwrap_or_default().contains("found 2.0.0"));

        c.install_update(InstallUpdateRequest {
            version: "2.0.0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        let u = wait_until_idle(&c).await;
        let last = u.last_install.as_option().unwrap();
        assert!(last.ok);
        assert_eq!(
            last.last_line,
            "args: update --channel stable --expect-version 2.0.0 -- \
             https://u/v1/releases/v2.0.0/manifest.json"
        );
        // From the dashboard: the owner restarts, not pinnad.
        assert!(!u.restart_pending);
    }

    #[tokio::test]
    async fn an_install_from_home_assistant_restarts_once_quiet() {
        let rig = release_rig("ha-install", "2.0.0");
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.check().await.unwrap();
        updater
            .install_release("2.0.0", false, Origin::HomeAssistant)
            .await
            .unwrap();
        let (c, _) = start_device_with(updater.clone()).await;
        let u = wait_until_idle(&c).await;
        assert!(u.last_install.as_option().unwrap().ok);
        assert!(u.restart_pending && updater.restart_pending());
        // "Start it later" keeps the running slot, and the restart waits for the owner.
        c.set_active_slot(slot_request("a")).await.unwrap();
        assert!(!updates(&c).await.restart_pending);
    }

    #[tokio::test]
    async fn an_install_a_tool_asked_for_restarts_once_quiet() {
        let rig = release_rig("brain-install", "2.0.0");
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.check().await.unwrap();
        updater
            .install_release("2.0.0", false, Origin::Brain)
            .await
            .unwrap();
        let (c, _) = start_device_with(updater.clone()).await;
        let u = wait_until_idle(&c).await;
        assert!(u.last_install.as_option().unwrap().ok);
        assert!(u.restart_pending && updater.restart_pending());
    }

    use std::time::SystemTime;

    /// A window of two hours that starts `start` minutes from now, in UTC:
    /// the zone the updater uses without a time zone setting. -60 is a
    /// window that is open now.
    fn window_from(start: i64) -> Window {
        let now = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .datetime();
        let minute = i64::from(now.hour()) * 60 + i64::from(now.minute());
        let at = |m: i64| m.rem_euclid(24 * 60) as u16;
        Window::new(at(minute + start), at(minute + start + 120)).unwrap()
    }

    fn automatically(window: Window) -> crate::updates::Policy {
        crate::updates::Policy {
            mode: InstallMode::Automatically,
            window,
            zone: None,
        }
    }

    /// An install that waits until the test lets it finish, so a test can
    /// change the policy while it runs without racing it.
    const HELD_INSTALL: &str =
        r#"while [ ! -e "$(dirname "$0")/go" ]; do sleep 0.05; done; echo "args: $*""#;

    fn finish_install(rig: &Rig) {
        let dir = rig.paths.run_dir.parent().unwrap();
        std::fs::write(dir.join("go"), "").unwrap();
    }

    async fn restarted(rig: &Rig) -> bool {
        for _ in 0..40 {
            if rig.reboot_reason().as_deref() == Some("update") {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    #[tokio::test]
    async fn an_automatic_install_starts_in_the_window_and_restarts_once_quiet() {
        let rig = release_rig("auto-install", "2.0.0");
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        // Nothing is planned before a check has found a release.
        assert!(updater.plan(SystemTime::now()).await.is_none());
        updater.check().await.unwrap();
        let now = SystemTime::now();
        let at = updater.plan(now).await.expect("a minute is planned");
        let ahead = at.as_second() - jiff::Timestamp::try_from(now).unwrap().as_second();
        assert!((0..=3600).contains(&ahead), "{ahead} s ahead");
        // The same minute until something changes.
        assert_eq!(updater.plan(now).await, Some(at));

        let (c, _) = start_device_full(updater.clone(), None, None, None, None, true).await;
        updater.fire_automatic(SystemTime::now()).await;
        let u = wait_until_idle(&c).await;
        let last = u.last_install.as_option().unwrap();
        assert!(last.ok);
        assert_eq!(
            last.last_line,
            "args: update --channel stable --expect-version 2.0.0 -- \
             https://u/v1/releases/v2.0.0/manifest.json"
        );
        // Inside the window and quiet: the satellite restarts by itself.
        assert!(u.restart_pending);
        assert!(restarted(&rig).await);
        // The install ran in this window: the next minute is in another one.
        let next = updater.plan(SystemTime::now()).await.unwrap();
        assert!(next.as_second() - jiff::Timestamp::now().as_second() > 3600);
    }

    #[tokio::test]
    async fn an_automatic_install_restarts_only_in_the_window() {
        let rig = release_rig_with("auto-outside", "2.0.0", "null", HELD_INSTALL);
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        updater.check().await.unwrap();
        assert!(updater.plan(SystemTime::now()).await.is_some());
        let (c, _) = start_device_full(updater.clone(), None, None, None, None, true).await;
        updater.fire_automatic(SystemTime::now()).await;
        // The window ends before the install does.
        updater.set_automatic(automatically(window_from(120)));
        finish_install(&rig);
        let u = wait_until_idle(&c).await;
        assert!(u.last_install.as_option().unwrap().ok);
        assert!(u.restart_pending && updater.restart_pending());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!updater.restart_due());
        assert_eq!(rig.reboot_reason(), None);
        // The dashboard's Restart now works at any time.
        c.reboot(RebootRequest::default()).await.unwrap();
        assert_eq!(rig.reboot_reason().as_deref(), Some("user"));
        std::fs::remove_file(rig.paths.run_dir.join("reboot-reason")).unwrap();
        // The next window opens.
        updater.set_automatic(automatically(window_from(-60)));
        assert!(restarted(&rig).await);
    }

    #[tokio::test]
    async fn switching_to_manually_after_an_automatic_install_leaves_the_restart_to_the_owner() {
        let rig = release_rig_with("auto-after", "2.0.0", "null", HELD_INSTALL);
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        updater.check().await.unwrap();
        assert!(updater.plan(SystemTime::now()).await.is_some());
        // No Brain: nothing restarts while the test looks.
        let (c, _) = start_device_with(updater.clone()).await;
        updater.fire_automatic(SystemTime::now()).await;
        // Outside the window when it finishes, so it waits for the window.
        updater.set_automatic(automatically(window_from(120)));
        finish_install(&rig);
        let u = wait_until_idle(&c).await;
        assert!(u.last_install.as_option().unwrap().ok && u.restart_pending);
        assert!(!updater.restart_due());
        // Manually, with the window open: the owner restarts, not pinnad.
        updater.set_automatic(crate::updates::Policy {
            window: window_from(-60),
            ..crate::updates::Policy::default()
        });
        assert!(updater.restart_pending());
        assert!(!updater.restart_due());
        // Back to automatically, in the window: due again.
        updater.set_automatic(automatically(window_from(-60)));
        assert!(updater.restart_due());
    }

    #[tokio::test]
    async fn switching_to_manually_cancels_a_planned_install_but_not_a_running_one() {
        let rig = release_rig_with("auto-manual", "2.0.0", "null", HELD_INSTALL);
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        updater.check().await.unwrap();
        assert!(updater.plan(SystemTime::now()).await.is_some());
        updater.set_automatic(crate::updates::Policy::default());
        assert!(updater.plan(SystemTime::now()).await.is_none());

        // A running install finishes like the owner's: no restart by itself.
        updater.set_automatic(automatically(window_from(-60)));
        assert!(updater.plan(SystemTime::now()).await.is_some());
        let (c, _) = start_device_full(updater.clone(), None, None, None, None, true).await;
        updater.fire_automatic(SystemTime::now()).await;
        updater.set_automatic(crate::updates::Policy::default());
        finish_install(&rig);
        let u = wait_until_idle(&c).await;
        assert!(u.last_install.as_option().unwrap().ok);
        assert!(!u.restart_pending);
    }

    #[tokio::test]
    async fn a_release_that_needs_a_new_boot_image_is_never_installed_automatically() {
        let rig = release_rig_with(
            "auto-level",
            "2.0.0",
            r#"{"kind":"boot_level","message":"Needs a new boot image: install it over USB."}"#,
            r#"echo "args: $*""#,
        );
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        updater.check().await.unwrap();
        assert!(updater.plan(SystemTime::now()).await.is_none());
        updater.fire_automatic(SystemTime::now()).await;
        assert!(!updater.get_updates().await.installing);
        assert!(
            updater
                .get_updates()
                .await
                .last_install
                .as_option()
                .is_none()
        );
    }

    #[tokio::test]
    async fn nothing_installs_automatically_without_a_channel() {
        // `off`, and pinnad.toml's manifest.
        for source in [
            Source::Channel(UpdateChannel::Off),
            Source::Manifest("https://u/v1/releases/v2.0.0/manifest.json".into()),
        ] {
            let rig = release_rig("auto-source", "2.0.0");
            let updater = Arc::new(rig.updater());
            updater.init_source(Source::Channel(UpdateChannel::Stable));
            updater.init_automatic(automatically(window_from(-60)));
            updater.check().await.unwrap();
            assert!(updater.plan(SystemTime::now()).await.is_some());
            updater.set_source(source.clone());
            assert!(
                updater.plan(SystemTime::now()).await.is_none(),
                "{source:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_version_that_failed_three_automatic_installs_is_skipped_until_the_owner_installs_it()
    {
        let rig = release_rig_with(
            "auto-failing",
            "2.0.0",
            "null",
            r#"echo "no route to updates.getpinna.dev" >&2; exit 1"#,
        );
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.init_automatic(automatically(window_from(-60)));
        updater.check().await.unwrap();
        let (c, _) = start_device_full(updater.clone(), None, None, None, None, false).await;
        for attempt in 1..=3 {
            // The window that ran the last attempt is over before the next one.
            assert!(updater.plan(SystemTime::now()).await.is_some(), "{attempt}");
            updater.fire_automatic(SystemTime::now()).await;
            let u = wait_until_idle(&c).await;
            let last = u.last_install.as_option().unwrap();
            assert!(!last.ok, "{attempt}");
            assert_eq!(last.last_line, "no route to updates.getpinna.dev");
            assert!(!u.restart_pending);
            // Not planned for the window it just ran in.
            let again = updater.plan(SystemTime::now()).await;
            assert_eq!(again.is_some(), attempt < 3, "{attempt}");
            if let Some(at) = again {
                let now = jiff::Timestamp::now().as_second();
                assert!(at.as_second() - now > 3600, "{attempt}");
            }
        }
        // Still shown to the owner, who installs it by hand.
        let u = updater.get_updates().await;
        assert_eq!(u.release.as_option().unwrap().version, "2.0.0");
        updater
            .install_release("2.0.0", false, Origin::Dashboard)
            .await
            .unwrap();
        wait_until_idle(&c).await;
        assert!(updater.plan(SystemTime::now()).await.is_some());
    }

    #[tokio::test]
    async fn a_release_in_the_other_slot_restarts_once_quiet_for_a_tool_but_not_the_dashboard() {
        for (origin, marked) in [(Origin::Brain, true), (Origin::Dashboard, false)] {
            // Held back in slot b, booting at the next restart; or already next.
            for (state, action) in [
                (
                    st(Slot::A, (0, true), (3, false)),
                    pinna_api::ReleaseAction::RELEASE_ACTION_START,
                ),
                (
                    st(Slot::B, (0, true), (3, false)),
                    pinna_api::ReleaseAction::RELEASE_ACTION_RESTART,
                ),
            ] {
                let rig = release_rig("brain-held", "2.0.0");
                rig.slots("a", state, "2.0.0", &slot_key());
                let updater = Arc::new(rig.updater());
                updater.init_source(Source::Channel(UpdateChannel::Stable));
                updater.check().await.unwrap();
                let shown = updater.get_updates().await;
                assert_eq!(
                    shown.release.as_option().unwrap().action.as_known(),
                    Some(action)
                );
                updater
                    .install_release("2.0.0", false, origin)
                    .await
                    .unwrap();
                assert_eq!(updater.restart_pending(), marked, "{origin:?} {action:?}");
            }
        }
    }

    #[tokio::test]
    async fn checks_say_why_they_dont_run() {
        let rig = Rig::new("checks-off", "exit 1");
        let updater = Arc::new(rig.updater());
        let (c, _) = start_device_with(updater.clone()).await;
        // Off.
        let err = c
            .check_for_updates(CheckForUpdatesRequest::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert!(err.message.unwrap_or_default().contains("Updates are off"));

        // A check that can't reach the service keeps nothing and says why.
        let rig = Rig::new(
            "checks-down",
            r#"echo '{"ok":false,"kind":"no_answer","message":"updates.getpinna.dev did not answer. Check that the satellite can reach the internet."}'; exit 1"#,
        );
        let updater = Arc::new(rig.updater());
        updater.init_source(Source::Channel(UpdateChannel::Beta));
        let (c, _) = start_device_with(updater).await;
        c.check_for_updates(CheckForUpdatesRequest::default())
            .await
            .unwrap();
        let u = updates(&c).await;
        assert!(u.release.as_option().is_none());
        assert!(
            u.check
                .as_option()
                .unwrap()
                .error
                .starts_with("updates.getpinna.dev did not answer")
        );

        // The clock isn't set.
        let rig = Rig::new("checks-clock", "exit 1");
        let mut paths = rig.paths.clone();
        paths.clock = crate::updates::Clock::Fixed(false);
        let updater = Arc::new(Updater::new(paths));
        updater.init_source(Source::Channel(UpdateChannel::Stable));
        updater.check().await.unwrap();
        let u = updater.get_updates().await;
        assert!(
            u.check
                .as_option()
                .unwrap()
                .error
                .contains("clock is not set")
        );
    }

    #[tokio::test]
    async fn set_active_slot_switches_and_restarts() {
        let rig = Rig::new("switch", "");
        let before = st(Slot::A, (0, true), (0, true));
        rig.slots("a", before, "0.9", &slot_key());
        let (c, _) = start_device_with(rig.updater()).await;
        assert_eq!(updates(&c).await.slots[1].version, "0.9");

        c.set_active_slot(slot_request("b")).await.unwrap();
        assert_eq!(rig.state(), Some(st(Slot::B, (0, true), (3, false))));
        assert_eq!(rig.reboot_reason().as_deref(), Some("switch-slot"));
    }

    #[tokio::test]
    async fn set_active_slot_puts_the_state_back_when_the_restart_fails() {
        let rig = Rig::new("switch-noreboot", "");
        let before = st(Slot::A, (0, true), (0, true));
        rig.slots("a", before, "0.9", &slot_key());
        let mut paths = rig.paths.clone();
        paths.reboot = vec!["false".into()];
        let (c, _) = start_device_with(Updater::new(paths)).await;

        let err = c.set_active_slot(slot_request("b")).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::Internal);
        assert_eq!(rig.state(), Some(before));
        assert_eq!(rig.reboot_reason(), None);
    }

    #[tokio::test]
    async fn set_active_slot_keeps_the_running_slot() {
        let rig = Rig::new("keep", "");
        // An installed update waits in slot b.
        rig.slots("a", st(Slot::B, (0, true), (3, false)), "2.0", &slot_key());
        let (c, _) = start_device_with(rig.updater()).await;

        c.set_active_slot(slot_request("a")).await.unwrap();
        assert_eq!(rig.state(), Some(st(Slot::A, (0, true), (3, false))));
        assert_eq!(rig.reboot_reason(), None, "keeping doesn't restart");

        // Slot b hasn't been started: it can still be switched to.
        c.set_active_slot(slot_request("b")).await.unwrap();
        assert_eq!(rig.state(), Some(st(Slot::B, (0, true), (3, false))));
    }

    #[tokio::test]
    async fn set_active_slot_refusals_change_nothing() {
        use connectrpc::ErrorCode::{FailedPrecondition, InvalidArgument};
        let refused = async |rig: &Rig, slot: &str, code| {
            let before = rig.state();
            let (c, _) = start_device_with(rig.updater()).await;
            let err = c.set_active_slot(slot_request(slot)).await.unwrap_err();
            assert_eq!(
                err.code,
                code,
                "{slot}: {}",
                err.message.unwrap_or_default()
            );
            assert_eq!(rig.state(), before);
            assert_eq!(rig.reboot_reason(), None);
        };
        let good = st(Slot::A, (0, true), (0, true));

        let rig = Rig::new("refuse-name", "");
        rig.slots("a", good, "0.9", &slot_key());
        refused(&rig, "c", InvalidArgument).await;

        let rig = Rig::new("refuse-no-init", "");
        std::fs::write(&rig.paths.misc, vec![0u8; 0x80000]).unwrap();
        refused(&rig, "b", FailedPrecondition).await;

        // The running slot is on trial: slot a is its only fallback.
        let rig = Rig::new("refuse-trial", "");
        rig.slots("b", st(Slot::B, (0, true), (2, false)), "0.9", &slot_key());
        refused(&rig, "a", FailedPrecondition).await;

        // Slot b failed its trial.
        let rig = Rig::new("refuse-failed", "");
        rig.slots("a", st(Slot::A, (0, true), (0, false)), "0.9", &slot_key());
        refused(&rig, "b", FailedPrecondition).await;

        // Signed with another key.
        let rig = Rig::new("refuse-key", "");
        rig.slots("a", good, "0.9", &SigningKey::from_bytes(&[1; 32]));
        refused(&rig, "b", FailedPrecondition).await;

        // A corrupted top hash block.
        let rig = Rig::new("refuse-hash", "");
        rig.slots("a", good, "0.9", &slot_key());
        let b = rig.paths.parts.path("system_b");
        let mut img = std::fs::read(&b).unwrap();
        let last = img.len() - 1;
        img[last] ^= 0xff;
        std::fs::write(&b, img).unwrap();
        refused(&rig, "b", FailedPrecondition).await;
    }

    #[tokio::test]
    async fn set_active_slot_waits_for_an_install() {
        let rig = Rig::new("switch-installing", "sleep 2");
        rig.slots("a", st(Slot::A, (0, true), (0, true)), "0.9", &slot_key());
        let before = rig.state();
        let (c, _) = start_device_with(rig.updater()).await;
        c.install_update(install_request("http://10.0.0.2:8000/manifest.json"))
            .await
            .unwrap();
        let err = c.set_active_slot(slot_request("b")).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::FailedPrecondition);
        assert_eq!(rig.state(), before);
    }

    #[tokio::test]
    async fn reboot_runs_the_command() {
        let rig = Rig::new("reboot", "");
        let (c, _) = start_device_with(rig.updater()).await;
        c.reboot(RebootRequest::default()).await.unwrap();

        let mut paths = rig.paths.clone();
        paths.reboot = vec!["false".into()];
        let (c, _) = start_device_with(Updater::new(paths)).await;
        let err = c.reboot(RebootRequest::default()).await.unwrap_err();
        assert_eq!(err.code, connectrpc::ErrorCode::Internal);
    }
}
