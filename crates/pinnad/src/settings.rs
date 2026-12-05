//! Settings that Home Assistant or the local API change at runtime, persisted on /var.

pub const FILE_MODE: u32 = 0o644;

use pinna_audio::tone;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    HomeAssistant,
    Standalone,
}

impl Mode {
    pub fn is_home_assistant(&self) -> bool {
        *self == Self::HomeAssistant
    }

    /// The Home Assistant "Voice mode" select's option for this mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::HomeAssistant => pinna_esphome::MODE_HOME_ASSISTANT,
            Self::Standalone => pinna_esphome::MODE_STANDALONE,
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        [Self::HomeAssistant, Self::Standalone]
            .into_iter()
            .find(|mode| mode.label() == label)
    }

    /// The voice features the ESPHome device info advertises: none in
    /// standalone mode, so Home Assistant offers no Assist satellite.
    pub fn voice_feature_flags(self) -> u32 {
        match self {
            Self::HomeAssistant => pinna_esphome::VOICE_FEATURE_FLAGS,
            Self::Standalone => 0,
        }
    }
}

/// The "Wake sound tone" select, as stored in settings.toml (ADR 0007).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WakeSoundTone {
    #[default]
    Soft,
    Low,
    Classic,
}

impl WakeSoundTone {
    pub const ALL: [WakeSoundTone; 3] = [Self::Soft, Self::Low, Self::Classic];

    /// The name Home Assistant's select shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => pinna_esphome::WAKE_TONE_SOFT,
            Self::Low => pinna_esphome::WAKE_TONE_LOW,
            Self::Classic => pinna_esphome::WAKE_TONE_CLASSIC,
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.label() == s)
    }

    pub fn tone(self) -> tone::WakeTone {
        match self {
            Self::Soft => tone::WakeTone::Soft,
            Self::Low => tone::WakeTone::Low,
            Self::Classic => tone::WakeTone::Classic,
        }
    }
}

/// The "Timer alarm sound" select, as stored in settings.toml (ADR 0007).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimerAlarmSound {
    #[default]
    Beeps,
    Chimes,
    Bell,
}

impl TimerAlarmSound {
    pub const ALL: [TimerAlarmSound; 3] = [Self::Beeps, Self::Chimes, Self::Bell];

    /// The name Home Assistant's select shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Beeps => pinna_esphome::ALARM_BEEPS,
            Self::Chimes => pinna_esphome::ALARM_CHIMES,
            Self::Bell => pinna_esphome::ALARM_BELL,
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.label() == s)
    }

    pub fn sound(self) -> tone::AlarmSound {
        match self {
            Self::Beeps => tone::AlarmSound::Beeps,
            Self::Chimes => tone::AlarmSound::Chimes,
            Self::Bell => tone::AlarmSound::Bell,
        }
    }
}

/// A gesture of the Action button that owners give an action (ADR 0048).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// A press that found nothing on the ring to act on.
    Press,
    /// Two presses within 400 ms.
    DoublePress,
    /// A hold of 2 s.
    Hold,
}

impl Gesture {
    pub const ALL: [Gesture; 3] = [Self::Press, Self::DoublePress, Self::Hold];

    /// What the gesture does until the owner chooses: today's button. On a
    /// satellite where the baby monitor works (`baby_monitor`: standalone
    /// mode, in a group), a hold turns it on and off (ADR 0046).
    pub fn default_action(self, baby_monitor: bool) -> ButtonAction {
        match self {
            Self::Press => ButtonAction::Request,
            Self::Hold if baby_monitor => ButtonAction::BabyMonitor,
            Self::DoublePress | Self::Hold => ButtonAction::Nothing,
        }
    }

    /// Its Home Assistant select.
    pub fn object_id(self) -> &'static str {
        match self {
            Self::Press => "action_press",
            Self::DoublePress => "action_double_press",
            Self::Hold => "action_hold",
        }
    }

    pub fn from_object_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.object_id() == id)
    }

    /// How logs and refusals name it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Press => "Press",
            Self::DoublePress => "Double press",
            Self::Hold => "Hold",
        }
    }
}

/// What a gesture of the Action button does, as stored in settings.toml
/// (ADR 0048).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    Nothing,
    Request,
    PlayPause,
    Mute,
    /// Hold only: a tap must not delete the timers.
    SwitchMode,
    /// Standalone mode only.
    Prompt,
    /// Hold only: turns the baby monitor on and off (ADR 0046).
    BabyMonitor,
}

impl ButtonAction {
    pub const ALL: [ButtonAction; 7] = [
        Self::Nothing,
        Self::Request,
        Self::PlayPause,
        Self::Mute,
        Self::SwitchMode,
        Self::Prompt,
        Self::BabyMonitor,
    ];

    /// The option Home Assistant's selects show.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => pinna_esphome::ACTION_NOTHING,
            Self::Request => pinna_esphome::ACTION_REQUEST,
            Self::PlayPause => pinna_esphome::ACTION_PLAY_PAUSE,
            Self::Mute => pinna_esphome::ACTION_MUTE,
            Self::SwitchMode => pinna_esphome::ACTION_SWITCH_MODE,
            Self::Prompt => pinna_esphome::ACTION_PROMPT,
            Self::BabyMonitor => pinna_esphome::ACTION_BABY_MONITOR,
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.label() == s)
    }

    /// Whether `gesture` may run it.
    pub fn allowed(self, gesture: Gesture) -> bool {
        !matches!(self, Self::SwitchMode | Self::BabyMonitor) || gesture == Gesture::Hold
    }
}

/// An action a newer pinnad wrote (ADR 0046 adds one for Hold) reads as
/// unset, so a rollback keeps the rest of the file.
fn lenient_action<'de, D>(deserializer: D) -> Result<Option<ButtonAction>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    match ButtonAction::deserialize(value.clone()) {
        Ok(action) => Ok(Some(action)),
        Err(_) => {
            tracing::warn!("unknown Action button action {value}; using the default");
            Ok(None)
        }
    }
}

fn lenient_mode<'de, D>(deserializer: D) -> Result<Mode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let mode = match value.as_str() {
        Some("standalone") => Mode::Standalone,
        Some("home_assistant") => Mode::HomeAssistant,
        _ => {
            tracing::warn!("unknown mode {value}; using Home Assistant");
            Mode::HomeAssistant
        }
    };
    Ok(mode)
}

/// Unknown keys are kept, not refused: after a rollback to an older image, a
/// key only the newer pinnad wrote must not reset the rest (mute included),
/// and must still be there after the next update (ADR 0007).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Which service runs voice requests (ADR 0017).
    #[serde(
        default,
        deserialize_with = "lenient_mode",
        skip_serializing_if = "Mode::is_home_assistant"
    )]
    pub mode: Mode,
    /// Speaker volume 0..=100 ("Volume" number, media player volume).
    pub volume: u8,
    /// Volume for replies and announcements; `None` follows `volume`.
    pub reply_volume: Option<u8>,
    /// Wake word sensitivity 0..=100 (LibreEcho's scale).
    pub wake_sensitivity: u8,
    /// LED ring brightness 0..=100.
    pub led_brightness: u8,
    /// Wake word detection on/off ("Wake word" switch).
    pub wake_word: bool,
    /// Software microphone mute (the Home Assistant switch).
    pub muted: bool,
    /// Point the listening ring at the talker ("Listening direction" switch).
    pub listening_direction: bool,
    /// A notification is pending ("Notification" switch). Persisted so an
    /// update, a crash or a power cut doesn't lose it before anyone saw it.
    pub notification: bool,
    /// The active wake words' ids, at most two (ADR 0013). `None` until they
    /// are first chosen: then `[wake] id` from pinnad.toml listens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake_words: Option<Vec<String>>,
    /// The name Home Assistant shows (ADR 0007). `None`: pinnad.toml's, else
    /// the model and the MAC suffix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friendly_name: Option<String>,
    /// The hostname, also the ESPHome node name (ADR 0010). `None`:
    /// pinnad.toml's `[device] name`, else `pinna-` and the MAC suffix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// An IANA zone name (ADR 0007). `None`: UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    /// A chime when listening starts. `None`: `[audio] wake_sound`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake_sound: Option<bool>,
    /// The dashboard address, e.g. `https://dot.example.com/` (ADR 0021).
    /// Checked and normalised (`check_url`). `None`: the `.local` name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The AirPlay receiver on or off ("AirPlay" switch, ADR 0011). Off by
    /// default: anyone on the network can play to it.
    pub airplay: bool,
    /// Bluetooth on or off ("Bluetooth" switch, ADR 0011). Off by default.
    #[serde(default)]
    pub bluetooth: bool,
    /// The Sendspin player on or off ("Sendspin" switch, ADR 0027). Off by
    /// default: anyone on the network can play to it.
    #[serde(default)]
    pub sendspin: bool,
    /// Where the satellite looks for releases ("Updates" select, ADR 0022).
    /// `None`: `updates::default_channel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<crate::updates::UpdateChannel>,
    /// Messages from the other members of the satellite group ("Group
    /// messages" switch, ADR 0026). `None`: on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_messages: Option<bool>,
    /// Calls from the other members of the satellite group ("Calls" switch,
    /// ADR 0037). `None`: on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<bool>,
    /// Whether releases install by themselves ("Install updates" select,
    /// ADR 0022). `None`: manually.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_updates: Option<crate::updates::auto::InstallMode>,
    /// The install window's start and end as `HH:MM`, local time (ADR 0022).
    /// `None`: 03:00 and 05:00. Both or neither is valid; a pair that
    /// isn't (equal, or not a time) reads as the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_window_start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_window_end: Option<String>,
    /// The daily update check names the hardware ("Include in the statistics"
    /// switch, ADR 0039). `None`: on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_in_statistics: Option<bool>,
    /// The chime that `wake_sound` plays (ADR 0007). `None`: soft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake_sound_tone: Option<WakeSoundTone>,
    /// The timer alarm's sound (ADR 0007). `None`: beeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timer_alarm_sound: Option<TimerAlarmSound>,
    /// What a press of Action does with nothing on the ring to act on
    /// (ADR 0048). `None`: a request.
    #[serde(
        default,
        deserialize_with = "lenient_action",
        skip_serializing_if = "Option::is_none"
    )]
    pub action_press: Option<ButtonAction>,
    /// The question Prompt asks on a press. Kept when the action changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_press_prompt: Option<String>,
    /// What a double press of Action does (ADR 0048). `None`: nothing.
    #[serde(
        default,
        deserialize_with = "lenient_action",
        skip_serializing_if = "Option::is_none"
    )]
    pub action_double_press: Option<ButtonAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_double_press_prompt: Option<String>,
    /// What a hold of Action does (ADR 0048). `None`: nothing.
    #[serde(
        default,
        deserialize_with = "lenient_action",
        skip_serializing_if = "Option::is_none"
    )]
    pub action_hold: Option<ButtonAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_hold_prompt: Option<String>,
    /// The baby monitor's *Sensitivity* (ADR 0046). `None`: medium.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baby_monitor_sensitivity: Option<crate::monitor::noise::Sensitivity>,
    /// Keys a newer pinnad wrote, kept as they are.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::HomeAssistant,
            volume: 50,
            reply_volume: None,
            wake_sensitivity: sensitivity_for_threshold(0.55),
            led_brightness: 100,
            wake_word: true,
            muted: false,
            listening_direction: true,
            notification: false,
            wake_words: None,
            friendly_name: None,
            hostname: None,
            time_zone: None,
            wake_sound: None,
            url: None,
            airplay: false,
            bluetooth: false,
            sendspin: false,
            update_channel: None,
            group_messages: None,
            calls: None,
            install_updates: None,
            install_window_start: None,
            install_window_end: None,
            include_in_statistics: None,
            wake_sound_tone: None,
            timer_alarm_sound: None,
            action_press: None,
            action_press_prompt: None,
            action_double_press: None,
            action_double_press_prompt: None,
            action_hold: None,
            action_hold_prompt: None,
            baby_monitor_sensitivity: None,
            extra: toml::Table::new(),
        }
    }
}

impl Settings {
    pub fn reply_volume(&self) -> u8 {
        self.reply_volume.unwrap_or(self.volume)
    }

    pub fn wake_threshold(&self) -> f32 {
        pinna_wakeword::WakeConfig::threshold_for_sensitivity(self.wake_sensitivity)
    }

    /// Whether the satellite takes messages from the group: on until the
    /// owner switches it off.
    pub fn group_messages(&self) -> bool {
        self.group_messages.unwrap_or(true)
    }

    /// Whether the satellite takes calls from the group: on until the owner
    /// switches it off.
    pub fn calls(&self) -> bool {
        self.calls.unwrap_or(true)
    }

    /// On until the owner switches it off.
    pub fn include_in_statistics(&self) -> bool {
        self.include_in_statistics.unwrap_or(true)
    }

    pub fn install_updates(&self) -> crate::updates::auto::InstallMode {
        self.install_updates
            .unwrap_or(crate::updates::auto::InstallMode::Manually)
    }

    pub fn wake_sound_tone(&self) -> WakeSoundTone {
        self.wake_sound_tone.unwrap_or_default()
    }

    pub fn timer_alarm_sound(&self) -> TimerAlarmSound {
        self.timer_alarm_sound.unwrap_or_default()
    }

    /// What `gesture` does (ADR 0048). `grouped`: the satellite is in a
    /// satellite group, where an unset Hold in standalone mode turns the baby
    /// monitor on and off (ADR 0046). An action the gesture may not run,
    /// written by hand, reads as the default.
    pub fn action(&self, gesture: Gesture, grouped: bool) -> ButtonAction {
        let set = match gesture {
            Gesture::Press => self.action_press,
            Gesture::DoublePress => self.action_double_press,
            Gesture::Hold => self.action_hold,
        };
        let baby_monitor = grouped && self.mode == Mode::Standalone;
        set.filter(|a| a.allowed(gesture))
            .unwrap_or(gesture.default_action(baby_monitor))
    }

    /// The question Prompt asks for `gesture`; empty until one is saved.
    pub fn prompt(&self, gesture: Gesture) -> &str {
        match gesture {
            Gesture::Press => &self.action_press_prompt,
            Gesture::DoublePress => &self.action_double_press_prompt,
            Gesture::Hold => &self.action_hold_prompt,
        }
        .as_deref()
        .unwrap_or("")
    }

    /// Set what `gesture` does. A prompt replaces its question; `None`
    /// keeps it.
    pub fn set_gesture(&mut self, gesture: Gesture, action: ButtonAction, prompt: Option<String>) {
        let (slot, question) = match gesture {
            Gesture::Press => (&mut self.action_press, &mut self.action_press_prompt),
            Gesture::DoublePress => (
                &mut self.action_double_press,
                &mut self.action_double_press_prompt,
            ),
            Gesture::Hold => (&mut self.action_hold, &mut self.action_hold_prompt),
        };
        *slot = Some(action);
        if let Some(prompt) = prompt {
            *question = Some(prompt);
        }
    }

    pub fn baby_monitor_sensitivity(&self) -> crate::monitor::noise::Sensitivity {
        self.baby_monitor_sensitivity.unwrap_or_default()
    }

    /// The install window; the default for a pair that is not valid.
    pub fn install_window(&self) -> crate::updates::auto::Window {
        use crate::updates::auto::{Window, parse_time};
        let time = |t: &Option<String>, default: u16| match t {
            Some(t) => parse_time(t).unwrap_or(default),
            None => default,
        };
        Window::new(
            time(&self.install_window_start, Window::DEFAULT.start()),
            time(&self.install_window_end, Window::DEFAULT.end()),
        )
        .unwrap_or(Window::DEFAULT)
    }
}

/// Inverse of `WakeConfig::threshold_for_sensitivity`, for a configured threshold.
pub fn sensitivity_for_threshold(threshold: f32) -> u8 {
    ((0.85 - threshold) / 0.0044).round().clamp(0.0, 100.0) as u8
}

/// The most characters a friendly name may have.
pub const NAME_MAX_CHARS: usize = 64;
/// The most bytes: an mDNS TXT string holds 255, `friendly_name=` included.
const NAME_MAX_BYTES: usize = 200;

/// A friendly name as it is stored, or why it can't be one.
pub fn check_friendly_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the satellite a name.".into());
    }
    // Zero-width and other invisible characters alone make no name.
    let invisible = |c: char| {
        c.is_whitespace()
            || matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}')
    };
    if name.chars().all(invisible) {
        return Err("Give the satellite a name.".into());
    }
    if name.chars().any(char::is_control) {
        return Err("A name can't contain line breaks or other control characters.".into());
    }
    if name.chars().count() > NAME_MAX_CHARS || name.len() > NAME_MAX_BYTES {
        return Err(format!(
            "A name can have at most {NAME_MAX_CHARS} characters."
        ));
    }
    Ok(name.to_owned())
}

/// A hostname as it is stored (lowercase, one label), or why it can't be one.
pub fn check_hostname(name: &str) -> Result<String, String> {
    let name = name.trim();
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    if name.is_empty() {
        return Err("Enter a hostname.".into());
    }
    if name.ends_with(".local") {
        return Err("Leave out .local: the satellite adds it.".into());
    }
    if name == "localhost" {
        return Err("The hostname can't be localhost.".into());
    }
    if !crate::identity::valid_hostname(&name) {
        return Err(
            "A hostname is 1 to 63 letters, digits and hyphens, and doesn't start or end with a hyphen."
                .into(),
        );
    }
    Ok(name)
}

/// The dashboard address as it is stored (`scheme://host[:port]/`), `None` when
/// it is cleared, or why it can't be one.
pub fn check_url(s: &str) -> Result<Option<String>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let start = "Enter the full address, starting with http:// or https://.";
    if s.chars().any(char::is_whitespace) {
        return Err("An address has no spaces.".into());
    }
    let url = url::Url::parse(s).map_err(|e| match e {
        url::ParseError::InvalidPort => "That port doesn't exist: use 1 to 65535.".to_string(),
        _ => start.to_string(),
    })?;
    if !matches!(url.scheme(), "http" | "https") || !s.contains("://") {
        return Err(start.into());
    }
    let Some(host) = url.host_str() else {
        return Err("The address needs a host name, like dot.example.com.".into());
    };
    // Addresses other satellites and browsers elsewhere can't reach.
    let unreachable = match url.host() {
        Some(url::Host::Ipv4(a)) => {
            a.is_loopback() || a.is_unspecified() || a.octets()[..3] == [10, 42, 0]
        }
        Some(url::Host::Ipv6(a)) => {
            a.is_loopback() || a.is_unspecified() || a.segments()[0] & 0xffc0 == 0xfe80
        }
        Some(url::Host::Domain(d)) => d == "localhost",
        None => false,
    };
    if unreachable {
        return Err(format!(
            "Other satellites can't reach {host}: use an address on your network."
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Leave out the user name and password.".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("Leave out everything after the host name and port.".into());
    }
    if !matches!(url.path(), "" | "/") {
        return Err("Leave out the path: the address ends after the host name and port.".into());
    }
    // `Url` lowercases the scheme and host and drops a default port.
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(Some(format!("{}://{host}{port}/", url.scheme())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn sensitivity_roundtrip() {
        assert_eq!(sensitivity_for_threshold(0.55), 68);
        let s = Settings {
            wake_sensitivity: 68,
            ..Default::default()
        };
        assert!((s.wake_threshold() - 0.5508).abs() < 1e-4);
        assert_eq!(sensitivity_for_threshold(0.9), 0);
        assert_eq!(sensitivity_for_threshold(0.1), 100);
    }

    #[test]
    fn friendly_names() {
        assert_eq!(check_friendly_name("  Büro  ").unwrap(), "Büro");
        assert!(check_friendly_name(" ").is_err());
        assert!(check_friendly_name("\u{200B}").is_err());
        assert!(check_friendly_name("Dot\u{200B}").is_ok());
        assert!(check_friendly_name("Kitchen\nDot").is_err());
        assert!(check_friendly_name(&"a".repeat(64)).is_ok());
        assert!(check_friendly_name(&"a".repeat(65)).is_err());
        // 64 characters, but more bytes than an mDNS TXT string holds.
        assert!(check_friendly_name(&"🔊".repeat(64)).is_err());
    }

    #[test]
    fn hostnames() {
        assert_eq!(check_hostname(" Kitchen-Dot. ").unwrap(), "kitchen-dot");
        assert_eq!(check_hostname("dot2").unwrap(), "dot2");
        assert_eq!(check_hostname(" ").unwrap_err(), "Enter a hostname.");
        assert!(
            check_hostname("kitchen.local")
                .unwrap_err()
                .contains(".local")
        );
        assert!(check_hostname("localhost").is_err());
        for bad in ["-x", "x-", "a.b", "küche", "a b", &"a".repeat(64)] {
            assert!(check_hostname(bad).is_err(), "{bad:?}");
        }
        assert!(check_hostname(&"a".repeat(63)).is_ok());
    }

    #[test]
    fn dashboard_urls() {
        for unreachable in [
            "http://10.42.0.1/",
            "http://127.0.0.1/",
            "http://localhost:8080/",
            "http://[fe80::1]/",
            "http://[::1]/",
        ] {
            assert!(
                check_url(unreachable).unwrap_err().contains("can't reach"),
                "{unreachable}"
            );
        }
        assert!(check_url("http://x:99999/").unwrap_err().contains("port"));
        assert!(
            check_url("https://dot.example.com/ extra")
                .unwrap_err()
                .contains("spaces")
        );
        assert_eq!(check_url("  ").unwrap(), None);
        assert_eq!(check_url("").unwrap(), None);
        assert_eq!(
            check_url(" HTTPS://Dot.Example.com ").unwrap().unwrap(),
            "https://dot.example.com/"
        );
        assert_eq!(
            check_url("http://dot.example.com:80/").unwrap().unwrap(),
            "http://dot.example.com/"
        );
        assert_eq!(
            check_url("https://dot.example.com:443").unwrap().unwrap(),
            "https://dot.example.com/"
        );
        assert_eq!(
            check_url("http://192.168.1.20:8080/").unwrap().unwrap(),
            "http://192.168.1.20:8080/"
        );
        assert_eq!(
            check_url("http://[2001:db8::1]:8080").unwrap().unwrap(),
            "http://[2001:db8::1]:8080/"
        );
        for bad in [
            "dot.example.com",
            "dot.example.com:8080",
            "ftp://dot.example.com/",
            "mailto:me@example.com",
            "http://",
            "http://user:pw@dot.example.com/",
            "http://user@dot.example.com/",
            "http://dot.example.com/?a=1",
            "http://dot.example.com/#top",
            "http://dot.example.com/ui/",
            "http://dot.example.com:99999/",
            "not a url",
        ] {
            assert!(check_url(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn home_assistant_mode_keeps_the_settings_file_unchanged() {
        assert_eq!(
            toml::to_string(&Settings::default()).unwrap(),
            "volume = 50\n\
             wake_sensitivity = 68\n\
             led_brightness = 100\n\
             wake_word = true\n\
             muted = false\n\
             listening_direction = true\n\
             notification = false\n\
             airplay = false\n\
             bluetooth = false\n\
             sendspin = false\n"
        );
    }

    #[test]
    fn an_unknown_mode_falls_back_without_losing_mute() {
        let (settings, dropped) =
            crate::store::salvage("mode = 'martian'\nmuted = true\n", &Settings::default());
        assert!(dropped.is_empty());
        assert_eq!(settings.mode, Mode::HomeAssistant);
        assert!(settings.muted);
    }

    #[test]
    fn standalone_mode_round_trips() {
        let settings = Settings {
            mode: Mode::Standalone,
            ..Default::default()
        };
        let text = toml::to_string(&settings).unwrap();
        assert!(text.contains("mode = \"standalone\""), "{text}");
        let (loaded, dropped) = crate::store::salvage(&text, &Settings::default());
        assert!(dropped.is_empty());
        assert_eq!(loaded, settings);
    }

    #[test]
    fn reply_volume_follows_volume() {
        let mut s = Settings {
            volume: 30,
            ..Default::default()
        };
        assert_eq!(s.reply_volume(), 30);
        s.reply_volume = Some(80);
        assert_eq!(s.reply_volume(), 80);
    }

    /// ADR 0048: today's button until the owner chooses, each gesture on its
    /// own key, and an action from a newer pinnad read as unset.
    #[test]
    fn action_gestures_default_store_and_read_leniently() {
        let mut s = Settings::default();
        assert_eq!(s.action(Gesture::Press, false), ButtonAction::Request);
        assert_eq!(s.action(Gesture::DoublePress, false), ButtonAction::Nothing);
        assert_eq!(s.action(Gesture::Hold, false), ButtonAction::Nothing);
        assert_eq!(s.prompt(Gesture::Press), "");

        s.set_gesture(
            Gesture::Hold,
            ButtonAction::Prompt,
            Some("Lights off?".into()),
        );
        // A new action keeps the question.
        s.set_gesture(Gesture::Hold, ButtonAction::SwitchMode, None);
        assert_eq!(s.prompt(Gesture::Hold), "Lights off?");
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("action_hold = \"switch_mode\""), "{text}");
        assert!(
            text.contains("action_hold_prompt = \"Lights off?\""),
            "{text}"
        );
        assert!(!text.contains("action_press"), "{text}");
        let read: Settings = toml::from_str(&text).unwrap();
        assert_eq!(read, s);

        // Switch mode written by hand for a press reads as the default.
        let read: Settings = toml::from_str("action_press = \"switch_mode\"\n").unwrap();
        assert_eq!(read.action(Gesture::Press, false), ButtonAction::Request);
        // An action this pinnad doesn't know keeps the rest of the file.
        let read: Settings = toml::from_str("action_hold = \"wave\"\nvolume = 30\n").unwrap();
        assert_eq!(read.action(Gesture::Hold, false), ButtonAction::Nothing);
        assert_eq!(read.volume, 30);
    }

    /// ADR 0046: an unset hold turns the baby monitor on and off in
    /// standalone mode in a group, and only a hold can.
    #[test]
    fn the_hold_defaults_to_the_baby_monitor_in_standalone_mode_in_a_group() {
        let mut s = Settings::default();
        assert_eq!(s.action(Gesture::Hold, true), ButtonAction::Nothing);
        s.mode = Mode::Standalone;
        assert_eq!(s.action(Gesture::Hold, false), ButtonAction::Nothing);
        assert_eq!(s.action(Gesture::Hold, true), ButtonAction::BabyMonitor);
        // The owner's choice stands, Nothing included.
        s.set_gesture(Gesture::Hold, ButtonAction::Nothing, None);
        assert_eq!(s.action(Gesture::Hold, true), ButtonAction::Nothing);
        s.set_gesture(Gesture::Hold, ButtonAction::BabyMonitor, None);
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("action_hold = \"baby_monitor\""), "{text}");
        // Written by hand for a press, it reads as the default.
        let read: Settings = toml::from_str("action_press = \"baby_monitor\"\n").unwrap();
        assert_eq!(read.action(Gesture::Press, true), ButtonAction::Request);
    }

    #[test]
    fn store_roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("pinnad-settings-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let (store, s, _) = Store::load(&path, FILE_MODE, Settings::default());
        assert_eq!(s, Settings::default());
        assert_eq!(s.wake_sound_tone(), WakeSoundTone::Soft);
        assert_eq!(s.timer_alarm_sound(), TimerAlarmSound::Beeps);
        // Never chosen: the key is left out, so the pinnad.toml word applies.
        store.save(&s);
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("wake_words")
        );
        // Chosen as none: kept as an empty list, not as "never chosen".
        let none = Settings {
            wake_words: Some(Vec::new()),
            ..Default::default()
        };
        store.save(&none);
        assert_eq!(Store::load(&path, FILE_MODE, Settings::default()).1, none);
        let changed = Settings {
            volume: 33,
            reply_volume: Some(70),
            wake_word: false,
            notification: true,
            wake_words: Some(vec!["hey_jarvis_v0.1".into(), "okay_nabu".into()]),
            ..Default::default()
        };
        store.save(&changed);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("wake_words")
        );
        assert_eq!(
            Store::load(&path, FILE_MODE, Settings::default()).1,
            changed
        );
        // A key from a newer pinnad (after a rollback) keeps everything else.
        std::fs::write(
            &path,
            "muted = true\nvolume = 20\nsetting_from_the_future = [1, 2]\n",
        )
        .unwrap();
        let rolled_back = Store::load(&path, FILE_MODE, Settings::default()).1;
        assert!(rolled_back.muted);
        assert_eq!(rolled_back.volume, 20);
        // ...and is written back, so it survives until the newer pinnad returns.
        store.save(&rolled_back);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("setting_from_the_future = [1, 2]"), "{text}");
        assert_eq!(
            Store::load(&path, FILE_MODE, Settings::default()).1,
            rolled_back
        );
        // The dashboard's settings: unset means "the file's", and stays out.
        assert!(
            !text.contains("friendly_name")
                && !text.contains("hostname")
                && !text.contains("time_zone")
                && !text.contains("wake_sound")
                && !text.contains("url")
                && !text.contains("group_messages")
                && !text.contains("calls")
                && !text.contains("install_")
                && !text.contains("include_in_statistics")
                && !text.contains("wake_sound_tone")
                && !text.contains("timer_alarm_sound")
                && !text.contains("baby_monitor")
        );
        assert!(rolled_back.group_messages());
        assert!(rolled_back.calls());
        assert!(rolled_back.include_in_statistics());
        let named = Settings {
            friendly_name: Some("Küche".into()),
            hostname: Some("kueche".into()),
            time_zone: Some("Europe/Berlin".into()),
            wake_sound: Some(true),
            url: Some("https://dot.example.com/".into()),
            group_messages: Some(false),
            calls: Some(false),
            install_updates: Some(crate::updates::auto::InstallMode::Automatically),
            install_window_start: Some("23:00".into()),
            install_window_end: Some("01:30".into()),
            include_in_statistics: Some(false),
            wake_sound_tone: Some(WakeSoundTone::Low),
            timer_alarm_sound: Some(TimerAlarmSound::Bell),
            baby_monitor_sensitivity: Some(crate::monitor::noise::Sensitivity::High),
            ..Default::default()
        };
        store.try_save(&named).unwrap();
        assert!(!named.group_messages());
        assert!(!named.calls());
        assert!(!named.include_in_statistics());
        let window = named.install_window();
        assert_eq!((window.start(), window.end()), (23 * 60, 90));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("install_updates = \"automatically\"")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("wake_sound_tone = \"low\""), "{text}");
        assert!(text.contains("timer_alarm_sound = \"bell\""), "{text}");
        assert!(
            text.contains("baby_monitor_sensitivity = \"high\""),
            "{text}"
        );
        assert_eq!(Store::load(&path, FILE_MODE, Settings::default()).1, named);
        // The old host names are no setting any more, but stay in the file.
        std::fs::write(&path, "allowed_hosts = [\"x\"]\n").unwrap();
        let old = Store::load(&path, FILE_MODE, Settings::default()).1;
        assert_eq!(old.url, None);
        assert!(old.extra.contains_key("allowed_hosts"));
        store.save(&old);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("allowed_hosts = [\"x\"]"), "{text}");
        std::fs::write(&path, "garbage = [").unwrap();
        assert_eq!(
            Store::load(&path, FILE_MODE, Settings::default()).1,
            Settings::default()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
