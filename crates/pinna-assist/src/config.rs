//! The standalone settings (`standalone.toml`): connections, the three slots,
//! the prompt and place, the owner's tools, MCP servers and stations
//! (ADR 0017 §"The pipeline"), and the satellite group (ADR 0026).
//!
//! The codec holds no secrets; keys live in `secrets.toml`. Unknown keys are
//! kept in `extra`, so a rollback never drops what a newer image wrote.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::presets::{ChatOverride, PresetId};
use crate::prompt::PROMPT_MAX;

/// At most this many radio stations.
pub const MAX_STATIONS: usize = 50;
/// At most this many owner MCP servers.
pub const MAX_MCP_SERVERS: usize = 8;
/// At most this many calendar accounts (ADR 0044).
pub const MAX_CALENDAR_ACCOUNTS: usize = 8;
/// At most this many calendars across the accounts (ADR 0044).
pub const MAX_CALENDARS: usize = 24;
/// A calendar's name is at most this many characters.
pub const CALENDAR_NAME_MAX: usize = 40;
/// An MCP server name is at most this many characters.
const MCP_NAME_MAX: usize = 24;
/// The silence that ends a request, in milliseconds: the default, and the
/// range the owner can choose from (ADR 0017).
pub const PAUSE_DEFAULT_MS: u32 = 800;
pub const PAUSE_MIN_MS: u32 = 500;
pub const PAUSE_MAX_MS: u32 = 2_000;

/// Everything in `standalone.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssistConfig {
    pub connections: Vec<Connection>,
    pub stt: Option<SlotConfig>,
    pub chat: Option<SlotConfig>,
    pub tts: Option<SlotConfig>,
    /// Advanced overrides for the brain slot.
    pub chat_override: ChatOverride,
    /// A BCP 47 tag such as `de` or `en-US`.
    pub language: Option<String>,
    pub place: Option<Place>,
    /// `None` means pinnad's voice rules, an empty string the context only.
    pub prompt: Option<String>,
    /// Open a follow-up window after every reply.
    pub follow_ups: bool,
    /// The silence that ends a spoken request or follow-up, in milliseconds
    /// (ADR 0017). Read it with [`AssistConfig::end_of_speech_pause`].
    pub end_of_speech_pause_ms: u32,
    /// When someone else speaks within the conversation's window, keep the
    /// conversation instead of starting a new one (ADR 0038).
    pub keep_conversation_on_new_speaker: bool,
    pub ack: Ack,
    /// Per-tool switches; an absent name means on, except for a device tool
    /// that starts off (pinnad's `install_update`, ADR 0017).
    pub tools: BTreeMap<String, bool>,
    pub stations: Vec<Station>,
    pub mcp_servers: Vec<McpServer>,
    /// The owner's calendar accounts (ADR 0044), without their addresses
    /// and passwords.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendar_accounts: Vec<CalendarAccount>,
    /// The accounts' calendars.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendars: Vec<Calendar>,
    /// The satellite group's switches and id (ADR 0026).
    #[serde(skip_serializing_if = "GroupConfig::is_default")]
    pub group: GroupConfig,
    /// The group's members, each an entry of its own at the top level, so
    /// an entry this image can't read costs that entry, not the list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub group_member: Vec<GroupMember>,
    /// Keys a newer pinnad wrote, kept as they are.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for AssistConfig {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            stt: None,
            chat: None,
            tts: None,
            chat_override: ChatOverride::default(),
            language: None,
            place: None,
            prompt: None,
            follow_ups: true,
            end_of_speech_pause_ms: PAUSE_DEFAULT_MS,
            keep_conversation_on_new_speaker: false,
            ack: Ack::default(),
            tools: BTreeMap::new(),
            stations: Vec::new(),
            mcp_servers: Vec::new(),
            calendar_accounts: Vec::new(),
            calendars: Vec::new(),
            group: GroupConfig::default(),
            group_member: Vec::new(),
            extra: toml::Table::new(),
        }
    }
}

impl AssistConfig {
    /// The silence that ends a request. A value outside the range, written
    /// by hand, gives the default.
    pub fn end_of_speech_pause(&self) -> Duration {
        let ms = end_of_speech_pause(self.end_of_speech_pause_ms).unwrap_or(PAUSE_DEFAULT_MS);
        Duration::from_millis(ms.into())
    }
}

/// The satellite group's `[group]` table (ADR 0026). Its key is in
/// `secrets.toml`, bound to `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// The *Satellite group* switch.
    pub on: bool,
    /// The group's id, 32 lowercase hex digits; empty in no group.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The *Control from the group* switch.
    pub control: bool,
    /// The *Answer once in the group* switch (ADR 0026).
    pub answer_once: bool,
    /// The *Share notes in the group* switch (ADR 0043).
    pub share_notes: bool,
    /// The baby monitor this satellite plays (ADR 0046), kept across
    /// restarts. Cleared with the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<RoomConfig>,
    /// Switches a newer pinnad keeps here, kept as they are.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for GroupConfig {
    fn default() -> Self {
        Self {
            on: false,
            id: String::new(),
            control: true,
            answer_once: true,
            share_notes: false,
            room: None,
            extra: toml::Table::new(),
        }
    }
}

/// The room a satellite plays (ADR 0046): the member's MAC and the mode the
/// listener asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomConfig {
    /// In lowercase colon form.
    pub mac: String,
    /// `on_noise` or `always`.
    pub mode: String,
}

impl GroupConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// One `[[group_member]]` entry: a member of the satellite group, this
/// satellite included. Never its mode or when it was last seen: those
/// change every minute and would rewrite the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMember {
    /// In lowercase colon form.
    pub mac: String,
    /// The last friendly name the search heard.
    #[serde(default)]
    pub name: String,
    pub version: u64,
    #[serde(default)]
    pub removed: bool,
    /// SHA-256 of the member's TLS public key, in 64 lowercase hex digits
    /// (ADR 0041). Absent until the key is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hash: Option<String>,
}

/// A base URL and an optional key (in `secrets.toml`), shared by slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub preset: PresetId,
    pub base_url: String,
    /// Bumped when the URL or the key changes; a slot is re-checked when it no
    /// longer matches `checked`.
    pub revision: u64,
}

/// One slot: which connection, which model or voice, and the revision that
/// last passed its save-time check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotConfig {
    pub connection: String,
    /// A model id, or the voice id for the text-to-speech slot.
    pub model: String,
    pub checked: u64,
    /// Text-to-speech only: the model that speaks the voice. Unset is the
    /// preset's ([`crate::presets::SpeechProtocol::tts_model`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_model: Option<String>,
}

/// A place for the weather tool and the prompt's context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    /// The place's IANA time zone, as the search found it, so setup can
    /// offer it for the satellite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

/// The acknowledgment played while a slow agent thinks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ack {
    pub enabled: bool,
    pub phrase: String,
}

impl Default for Ack {
    fn default() -> Self {
        Self {
            enabled: true,
            phrase: "One moment.".into(),
        }
    }
}

/// A Radio station the owner added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub name: String,
    pub url: String,
}

/// An owner MCP server. The URL is a secret; only the host is stored here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub host: String,
    pub enabled: bool,
    pub revision: u64,
}

/// A calendar account (ADR 0044). Its address and password are secrets;
/// only the host is stored here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarAccount {
    pub id: String,
    pub kind: CalendarKind,
    pub host: String,
    /// The user name; empty for a subscription.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// The account's own addresses as its server lists them, lowercased
    /// `mailto:` values: an attendee with one is the account's person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalendarKind {
    /// A CalDAV server, with a user name and a password.
    Caldav,
    /// An iCalendar file at an address. Read-only.
    Subscription,
}

/// One calendar of an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: String,
    pub account: String,
    /// A CalDAV calendar's address, as discovery found it; empty for a
    /// subscription, whose address is the account's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The server's name for it.
    pub server_name: String,
    /// The name the brain knows it by.
    pub name: String,
    pub enabled: bool,
    /// The id of the person whose calendar it is; empty for everyone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person: String,
    pub writable: bool,
    pub revision: u64,
}

/// A calendar's name as it is stored, or why it can't be one.
pub fn calendar_name(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("Enter a name for the calendar.".into());
    }
    if s.chars().count() > CALENDAR_NAME_MAX {
        return Err(format!(
            "A calendar's name has at most {CALENDAR_NAME_MAX} characters."
        ));
    }
    if s.chars().any(char::is_control) {
        return Err("A calendar's name can't hold control characters.".into());
    }
    Ok(s.to_string())
}

/// A BCP 47 tag as it is stored, or why it can't be one.
pub fn language(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("Enter a language like en or en-US.".into());
    }
    if !valid_language(s) {
        return Err("That isn't a language like en or en-US.".into());
    }
    Ok(s.to_string())
}

/// The primary subtag of a language tag, lowercase: `en` for `en-US`, `de`
/// for `de_DE`. Speech services take this, not the whole tag. Three-letter
/// primaries (`haw`, `yue`) stay as they are.
pub fn primary_language(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or(tag)
        .to_ascii_lowercase()
}

fn valid_language(s: &str) -> bool {
    let parts: Vec<&str> = s.split(['-', '_']).collect();
    let Some(first) = parts.first() else {
        return false;
    };
    if !(2..=3).contains(&first.len()) || !first.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if parts.len() > 3 {
        return false;
    }
    parts[1..]
        .iter()
        .all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// A connection base URL as it is stored, or why it can't be one.
pub fn base_url(s: &str) -> Result<String, String> {
    let s = s.trim();
    http_url(
        s,
        false,
        "Enter the full address, starting with http:// or https://.",
    )?;
    Ok(s.to_string())
}

/// An http(s) address with a host and no user name or password, or the
/// sentence why not. `start` asks for the whole address; a query is allowed
/// only where `query` says so. No sentence repeats the address.
pub fn http_url(s: &str, query: bool, start: &str) -> Result<url::Url, String> {
    if s.is_empty() {
        return Err(start.into());
    }
    if s.chars().any(char::is_whitespace) {
        return Err("An address has no spaces.".into());
    }
    let url = url::Url::parse(s).map_err(|error| match error {
        // `https://` alone starts right; what is missing is the host.
        url::ParseError::EmptyHost => "The address needs a host name.".to_string(),
        _ => start.to_string(),
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(start.into());
    }
    if url.host_str().is_none() {
        return Err("The address needs a host name.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Leave out the user name and password.".into());
    }
    if query {
        if url.fragment().is_some() {
            return Err("Leave out the # and everything after it.".into());
        }
    } else if url.query().is_some() || url.fragment().is_some() {
        return Err("Leave out everything after the path.".into());
    }
    Ok(url)
}

/// An MCP server name as it is stored, or why it can't be one.
pub fn mcp_name(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("Enter a name for the MCP server.".into());
    }
    if s.chars().count() > MCP_NAME_MAX
        || !s
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(format!(
            "A name is 1 to {MCP_NAME_MAX} lowercase letters, digits and hyphens."
        ));
    }
    Ok(s.to_string())
}

/// The silence that ends a request as it is stored, or why it can't be one.
pub fn end_of_speech_pause(ms: u32) -> Result<u32, String> {
    if !(PAUSE_MIN_MS..=PAUSE_MAX_MS).contains(&ms) {
        return Err("The pause is 0.5 to 2 seconds.".into());
    }
    Ok(ms)
}

/// The owner's prompt as it is stored, or why it can't be one.
pub fn prompt(s: &str) -> Result<String, String> {
    if s.chars().count() > PROMPT_MAX {
        return Err("The prompt is at most 4,000 characters.".into());
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {

    #[test]
    fn speech_services_get_the_primary_language_subtag() {
        assert_eq!(primary_language("en-US"), "en");
        assert_eq!(primary_language("de_DE"), "de");
        assert_eq!(primary_language("PT-br"), "pt");
        assert_eq!(primary_language("haw"), "haw");
    }

    use super::*;
    use crate::presets::{Delegation, HistoryPolicy};

    #[test]
    fn toml_round_trips_including_extra() {
        let text = r#"
language = "de"
follow_ups = false
future_key = 7

[[connections]]
id = "openai-1"
preset = "openai"
base_url = "https://api.openai.com/v1"
revision = 3

[stt]
connection = "openai-1"
model = "whisper-1"
checked = 3

[tts]
connection = "openai-1"
model = "nova"
checked = 3

[chat_override]
delegation = "hand_off"
history = { new_turn_only = {} }
first_text_s = 90

[place]
name = "Munich"
lat = 48.14
lon = 11.58

[ack]
enabled = true
phrase = "On it."

[tools]
weather = false

[[stations]]
name = "Radio"
url = "http://radio.example/stream"

[[mcp_servers]]
id = "m1"
name = "home"
host = "mcp.example"
enabled = true
revision = 1

[group]
on = true
id = "00112233445566778899aabbccddeeff"
control = false
answer_once = true
share_notes = true

[[group_member]]
mac = "02:00:00:00:00:01"
name = "Hall"
version = 1

[[group_member]]
mac = "02:00:00:00:00:02"
name = "Kitchen"
version = 3
removed = true

[future_table]
x = 1
"#;
        let c: AssistConfig = toml::from_str(text).unwrap();
        assert_eq!(c.language.as_deref(), Some("de"));
        assert!(!c.follow_ups);
        assert_eq!(c.connections.len(), 1);
        assert_eq!(c.stt.as_ref().unwrap().model, "whisper-1");
        assert_eq!(c.chat_override.delegation, Some(Delegation::HandOff));
        assert_eq!(c.stations[0].name, "Radio");
        assert_eq!(c.tools.get("weather"), Some(&false));
        assert!(c.extra.contains_key("future_key"));
        assert!(c.extra.contains_key("future_table"));
        assert!(c.group.on);
        assert!(!c.group.control);
        assert_eq!(c.group.id, "00112233445566778899aabbccddeeff");
        assert!(c.group.answer_once);
        assert!(c.group.share_notes);
        assert_eq!(
            c.group_member,
            [
                GroupMember {
                    mac: "02:00:00:00:00:01".into(),
                    name: "Hall".into(),
                    version: 1,
                    removed: false,
                    key_hash: None,
                },
                GroupMember {
                    mac: "02:00:00:00:00:02".into(),
                    name: "Kitchen".into(),
                    version: 3,
                    removed: true,
                    key_hash: None,
                },
            ]
        );

        let back: AssistConfig = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert_eq!(back.extra, c.extra);
    }

    #[test]
    fn defaults_are_what_the_design_says() {
        let c = AssistConfig::default();
        assert!(c.follow_ups);
        assert_eq!(
            c.end_of_speech_pause(),
            pinna_vad::EndpointConfig::REQUEST.silence
        );
        assert!(c.ack.enabled);
        assert!(c.stations.is_empty());
        assert!(c.mcp_servers.is_empty());
        // The satellite group is off, in no group, and Control from the
        // group is on (ADR 0026).
        assert!(!c.group.on);
        assert!(c.group.id.is_empty());
        assert!(c.group.control);
        assert!(c.group_member.is_empty());
        let from_empty: AssistConfig = toml::from_str("").unwrap();
        assert_eq!(from_empty, c);
        // Nor is the group written while it is as it starts.
        let text = toml::to_string(&c).unwrap();
        assert!(!text.contains("group"), "{text}");
        let from_bare: AssistConfig = toml::from_str("[group]\n").unwrap();
        assert_eq!(from_bare, c);
    }

    #[test]
    fn calendars_round_trip_and_aren_t_written_while_there_are_none() {
        let c = AssistConfig {
            calendar_accounts: vec![CalendarAccount {
                id: "cal-1".into(),
                kind: CalendarKind::Caldav,
                host: "caldav.icloud.com".into(),
                user: "anna@example.com".into(),
                addresses: vec!["mailto:anna@example.com".into()],
                revision: 2,
            }],
            calendars: vec![Calendar {
                id: "c1".into(),
                account: "cal-1".into(),
                url: "https://p52-caldav.icloud.com/123/calendars/home/".into(),
                server_name: "Home".into(),
                name: "Family".into(),
                enabled: true,
                person: String::new(),
                writable: true,
                revision: 1,
            }],
            ..AssistConfig::default()
        };
        let text = toml::to_string(&c).unwrap();
        assert!(text.contains("kind = \"caldav\""), "{text}");
        assert_eq!(toml::from_str::<AssistConfig>(&text).unwrap(), c);
        let none = toml::to_string(&AssistConfig::default()).unwrap();
        assert!(!none.contains("calendar"), "{none}");
    }

    #[test]
    fn a_calendar_name_is_short_and_not_empty() {
        assert_eq!(calendar_name("  Family "), Ok("Family".into()));
        assert!(calendar_name(" ").is_err());
        assert!(calendar_name(&"x".repeat(CALENDAR_NAME_MAX + 1)).is_err());
        assert!(calendar_name("a\nb").is_err());
        assert!(calendar_name(&"ü".repeat(CALENDAR_NAME_MAX)).is_ok());
    }

    #[test]
    fn a_pause_outside_the_range_gives_the_default() {
        let c: AssistConfig = toml::from_str("end_of_speech_pause_ms = 1500").unwrap();
        assert_eq!(c.end_of_speech_pause(), Duration::from_millis(1_500));
        for ms in [0, PAUSE_MIN_MS - 1, PAUSE_MAX_MS + 1] {
            let c = AssistConfig {
                end_of_speech_pause_ms: ms,
                ..AssistConfig::default()
            };
            assert_eq!(c.end_of_speech_pause(), Duration::from_millis(800), "{ms}");
            assert!(end_of_speech_pause(ms).is_err(), "{ms}");
        }
        assert_eq!(end_of_speech_pause(PAUSE_MIN_MS), Ok(PAUSE_MIN_MS));
        assert_eq!(end_of_speech_pause(PAUSE_MAX_MS), Ok(PAUSE_MAX_MS));
    }

    #[test]
    fn history_policy_round_trips() {
        for policy in [
            HistoryPolicy::Turns(10),
            HistoryPolicy::Bytes(65_536),
            HistoryPolicy::NewTurnOnly,
        ] {
            let o = ChatOverride {
                history: Some(policy),
                ..ChatOverride::default()
            };
            let back: ChatOverride = toml::from_str(&toml::to_string(&o).unwrap()).unwrap();
            assert_eq!(back, o);
        }
        let o = ChatOverride {
            reasoning: Some(crate::presets::Reasoning::None),
            ..ChatOverride::default()
        };
        let text = toml::to_string(&o).unwrap();
        assert_eq!(text.trim(), "reasoning = \"none\"");
        assert_eq!(toml::from_str::<ChatOverride>(&text).unwrap(), o);
    }

    #[test]
    fn languages() {
        for ok in ["de", "en", "en-US", "zh-Hant", "pt-BR", "de_DE"] {
            assert!(language(ok).is_ok(), "{ok}");
        }
        assert_eq!(
            language(" ").unwrap_err(),
            "Enter a language like en or en-US."
        );
        for bad in ["x", "englisch", "e", "en-US-extra-more", "de!", "d1"] {
            assert!(language(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn base_urls() {
        assert_eq!(
            base_url("https://api.openai.com/v1").unwrap(),
            "https://api.openai.com/v1"
        );
        assert!(base_url("http://192.168.1.5:11434/v1").is_ok());
        assert_eq!(
            base_url("").unwrap_err(),
            "Enter the full address, starting with http:// or https://."
        );
        assert_eq!(
            base_url("ftp://example.com").unwrap_err(),
            "Enter the full address, starting with http:// or https://."
        );
        assert_eq!(
            base_url("https://user:pass@example.com/v1").unwrap_err(),
            "Leave out the user name and password."
        );
        assert_eq!(
            base_url("https://example.com/v1?key=1").unwrap_err(),
            "Leave out everything after the path."
        );
        assert_eq!(
            base_url("not a url").unwrap_err(),
            "An address has no spaces."
        );
    }

    #[test]
    fn mcp_names() {
        assert_eq!(mcp_name(" home-1 ").unwrap(), "home-1");
        assert_eq!(
            mcp_name("").unwrap_err(),
            "Enter a name for the MCP server."
        );
        for bad in ["Home", "home_1", "höme", &"a".repeat(25)] {
            assert!(mcp_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn prompts() {
        assert_eq!(prompt("Be brief.").unwrap(), "Be brief.");
        assert!(prompt(&"a".repeat(PROMPT_MAX)).is_ok());
        assert_eq!(
            prompt(&"a".repeat(PROMPT_MAX + 1)).unwrap_err(),
            "The prompt is at most 4,000 characters."
        );
    }
}
