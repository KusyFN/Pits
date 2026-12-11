//! `dots.toml`: the owner's ChatGPT Dots settings and the bridge's token (ADR 0050).
//!
//! One file, readable only by its owner (mode 0600) because it holds the token. It sits
//! beside `settings.toml` rather than in it, and the token beside the settings rather than
//! in `secrets.toml`, so that this fork's feature stays in files of its own and Pinna's
//! files merge from upstream untouched. The token is bound to the address it was entered
//! for: a new address without a new token drops it.

use std::time::Duration;

use pinna_dots::{Endpoint, SessionConfig};
use pinna_http::Secret;
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "dots.toml";
pub const FILE_MODE: u32 = 0o600;

pub const IDLE_TIMEOUT_S: std::ops::RangeInclusive<u32> = 15..=600;
pub const MAX_CALL_S: std::ops::RangeInclusive<u32> = 60..=7_200;
pub const RECONNECT_MAX_S: std::ops::RangeInclusive<u32> = 5..=600;
/// Wake word ids are short slugs (ADR 0013); this bounds what the file may hold.
const MAX_WAKE_WORD: usize = 64;
/// dotdot generates 32 random bytes as hex; anything far longer is a paste mistake.
const MAX_TOKEN: usize = 512;
/// The wake word value that routes every active wake word to ChatGPT Dots.
pub const EVERY_WAKE_WORD: &str = "*";

/// The file as stored. Every field has a default, so an older file loads.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DotsFile {
    pub enabled: bool,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    pub wake_word: String,
    pub action_button: bool,
    pub idle_timeout_s: u32,
    pub max_call_s: u32,
    pub reconnect: bool,
    pub reconnect_max_s: u32,
    pub revision: u64,
    /// Keys a newer build wrote, kept across a rollback.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for DotsFile {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            token: None,
            wake_word: String::new(),
            action_button: false,
            // dotdot's bridge defaults: 90 s idle, 30 min a call.
            idle_timeout_s: 90,
            max_call_s: 1_800,
            reconnect: true,
            reconnect_max_s: 30,
            revision: 0,
            extra: toml::Table::new(),
        }
    }
}

/// Shows whether a token is set, never the token.
impl std::fmt::Debug for DotsFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DotsFile")
            .field("enabled", &self.enabled)
            .field("url", &self.url)
            .field("token_set", &self.token.is_some())
            .field("wake_word", &self.wake_word)
            .field("action_button", &self.action_button)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// An edit from the dashboard, before it is checked.
#[derive(Debug, Clone)]
pub struct Edit {
    pub revision: u64,
    pub enabled: bool,
    pub url: String,
    pub token: TokenEdit,
    pub wake_word: String,
    pub action_button: bool,
    pub idle_timeout_s: u32,
    pub max_call_s: u32,
    pub reconnect: bool,
    pub reconnect_max_s: u32,
}

#[derive(Debug, Clone)]
pub enum TokenEdit {
    Keep,
    Set(Secret),
    Clear,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid(String),
    Stale,
}

impl DotsFile {
    /// Applies `edit` to a copy, or says why not. Nothing changes on a refusal.
    pub fn apply(&self, edit: Edit) -> Result<DotsFile, Refusal> {
        if edit.revision != self.revision {
            return Err(Refusal::Stale);
        }
        let url = edit.url.trim().to_string();
        if !url.is_empty() {
            Endpoint::parse(&url).map_err(|e| Refusal::Invalid(format!("{e}.")))?;
        } else if edit.enabled {
            return Err(Refusal::Invalid(
                "Enter the bridge's address to turn ChatGPT Dots on.".into(),
            ));
        }
        check_range("Idle time", edit.idle_timeout_s, IDLE_TIMEOUT_S)?;
        check_range("Longest call", edit.max_call_s, MAX_CALL_S)?;
        check_range(
            "Longest reconnect wait",
            edit.reconnect_max_s,
            RECONNECT_MAX_S,
        )?;
        let wake_word = edit.wake_word.trim().to_string();
        let slug_ok = wake_word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if wake_word.len() > MAX_WAKE_WORD || !(wake_word == EVERY_WAKE_WORD || slug_ok) {
            return Err(Refusal::Invalid(
                "Choose a wake word from the list, every wake word or none.".into(),
            ));
        }
        let token = match edit.token {
            TokenEdit::Set(t) => {
                let t = t.expose().trim().to_string();
                if t.is_empty() || t.len() > MAX_TOKEN || t.chars().any(char::is_whitespace) {
                    return Err(Refusal::Invalid(
                        "The token must be one word of up to 512 characters, without spaces."
                            .into(),
                    ));
                }
                Some(t)
            }
            TokenEdit::Clear => None,
            // A token goes only to the address it was entered for.
            TokenEdit::Keep if url != self.url => None,
            TokenEdit::Keep => self.token.clone(),
        };
        if edit.enabled && token.is_none() {
            return Err(Refusal::Invalid(
                "Enter the bridge's token to turn ChatGPT Dots on: dotdot refuses connections without it."
                    .into(),
            ));
        }
        Ok(DotsFile {
            enabled: edit.enabled,
            url,
            token,
            wake_word,
            action_button: edit.action_button,
            idle_timeout_s: edit.idle_timeout_s,
            max_call_s: edit.max_call_s,
            reconnect: edit.reconnect,
            reconnect_max_s: edit.reconnect_max_s,
            revision: self.revision + 1,
            extra: self.extra.clone(),
        })
    }

    /// What the connection task needs, or `None` while off or incomplete.
    pub fn link(&self) -> Option<LinkSettings> {
        if !self.enabled {
            return None;
        }
        let endpoint = Endpoint::parse(&self.url).ok()?;
        let token = Secret::new(self.token.clone()?);
        Some(LinkSettings {
            endpoint,
            token,
            reconnect: self.reconnect,
            reconnect_max: Duration::from_secs(u64::from(self.reconnect_max_s)),
            idle_timeout: Duration::from_secs(u64::from(clamp(
                self.idle_timeout_s,
                IDLE_TIMEOUT_S,
            ))),
            max_call: Duration::from_secs(u64::from(clamp(self.max_call_s, MAX_CALL_S))),
        })
    }

    /// Whether the wake word `id` starts a ChatGPT Dots call.
    pub fn routes_wake_word(&self, id: &str) -> bool {
        self.enabled
            && !self.wake_word.is_empty()
            && (self.wake_word == EVERY_WAKE_WORD || self.wake_word == id)
    }

    pub fn token_last4(&self) -> String {
        self.token
            .as_deref()
            .map(|t| Secret::new(t).last4())
            .unwrap_or_default()
    }
}

/// The settings of one link, which the connection task holds.
#[derive(Debug, Clone)]
pub struct LinkSettings {
    pub endpoint: Endpoint,
    pub token: Secret,
    pub reconnect: bool,
    pub reconnect_max: Duration,
    pub idle_timeout: Duration,
    pub max_call: Duration,
}

impl LinkSettings {
    /// Whether moving to `other` needs a new connection: the address or the token changed.
    pub fn same_link(&self, other: &LinkSettings) -> bool {
        self.endpoint == other.endpoint && self.token.expose() == other.token.expose()
    }

    pub fn session(&self, device_id: &str) -> SessionConfig {
        SessionConfig {
            device_id: device_id.to_string(),
            idle_timeout: self.idle_timeout,
            max_call: self.max_call,
            ..SessionConfig::default()
        }
    }
}

fn check_range(what: &str, v: u32, range: std::ops::RangeInclusive<u32>) -> Result<(), Refusal> {
    if range.contains(&v) {
        Ok(())
    } else {
        Err(Refusal::Invalid(format!(
            "{what} must be between {} and {} seconds.",
            range.start(),
            range.end()
        )))
    }
}

fn clamp(v: u32, range: std::ops::RangeInclusive<u32>) -> u32 {
    v.clamp(*range.start(), *range.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(file: &DotsFile) -> Edit {
        Edit {
            revision: file.revision,
            enabled: true,
            url: "ws://100.80.1.2:8765".into(),
            token: TokenEdit::Set(Secret::new("abcdef0123456789")),
            wake_word: "hey_dot".into(),
            action_button: true,
            idle_timeout_s: 90,
            max_call_s: 1800,
            reconnect: true,
            reconnect_max_s: 30,
        }
    }

    #[test]
    fn a_complete_edit_saves_and_bumps_the_revision() {
        let f = DotsFile::default();
        let saved = f.apply(edit(&f)).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.token_last4(), "6789");
        assert!(saved.link().is_some());
        assert!(saved.routes_wake_word("hey_dot"));
        assert!(!saved.routes_wake_word("okay_nabu"));
    }

    #[test]
    fn a_stale_revision_is_refused() {
        let f = DotsFile {
            revision: 3,
            ..DotsFile::default()
        };
        let mut e = edit(&f);
        e.revision = 2;
        assert_eq!(f.apply(e), Err(Refusal::Stale));
    }

    #[test]
    fn a_new_address_without_a_new_token_drops_the_token() {
        let f = DotsFile::default();
        let saved = f.apply(edit(&f)).unwrap();
        let mut e = edit(&saved);
        e.token = TokenEdit::Keep;
        e.enabled = false;
        e.url = "wss://other.example.ts.net".into();
        let moved = saved.apply(e).unwrap();
        assert_eq!(moved.token, None);
    }

    #[test]
    fn the_same_address_keeps_the_token() {
        let f = DotsFile::default();
        let saved = f.apply(edit(&f)).unwrap();
        let mut e = edit(&saved);
        e.token = TokenEdit::Keep;
        assert_eq!(saved.apply(e).unwrap().token, saved.token);
    }

    #[test]
    fn turning_on_needs_an_address_and_a_token() {
        let f = DotsFile::default();
        let mut e = edit(&f);
        e.token = TokenEdit::Keep;
        assert!(matches!(f.apply(e), Err(Refusal::Invalid(_))));
        let mut e = edit(&f);
        e.url = String::new();
        assert!(matches!(f.apply(e), Err(Refusal::Invalid(_))));
    }

    #[test]
    fn bad_values_are_refused() {
        let f = DotsFile::default();
        for change in [
            |e: &mut Edit| e.url = "http://10.0.0.1".into(),
            |e: &mut Edit| e.idle_timeout_s = 5,
            |e: &mut Edit| e.max_call_s = 100_000,
            |e: &mut Edit| e.reconnect_max_s = 1,
            |e: &mut Edit| e.wake_word = "hey dot!".into(),
            |e: &mut Edit| e.token = TokenEdit::Set(Secret::new("two words")),
        ] {
            let mut e = edit(&f);
            change(&mut e);
            assert!(matches!(f.apply(e), Err(Refusal::Invalid(_))));
        }
    }

    #[test]
    fn every_wake_word_routes_all_of_them_and_none_routes_none() {
        let f = DotsFile::default();
        let mut e = edit(&f);
        e.wake_word = EVERY_WAKE_WORD.into();
        let all = f.apply(e).unwrap();
        assert!(all.routes_wake_word("okay_nabu"));
        let mut e = edit(&all);
        e.wake_word = String::new();
        e.token = TokenEdit::Keep;
        assert!(!all.apply(e).unwrap().routes_wake_word("hey_dot"));
    }

    #[test]
    fn off_has_no_link_and_routes_nothing() {
        let f = DotsFile {
            enabled: false,
            wake_word: EVERY_WAKE_WORD.into(),
            ..DotsFile::default()
        };
        assert!(f.link().is_none());
        assert!(!f.routes_wake_word("hey_dot"));
    }

    #[test]
    fn debug_output_never_contains_the_token() {
        let f = DotsFile::default();
        let saved = f.apply(edit(&f)).unwrap();
        for shown in [format!("{saved:?}"), format!("{:?}", saved.link().unwrap())] {
            assert!(!shown.contains("abcdef0123456789"), "{shown}");
        }
    }
}
