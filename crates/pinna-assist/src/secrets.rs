//! The `secrets.toml` codec and URL-bound provider credentials (ADR 0017
//! §"Secrets").
//!
//! The file representation contains strings for TOML only. The in-memory
//! representation wraps keys and MCP URLs in [`Secret`], and its debug output
//! contains no credential material. An MCP server's credential (ADR 0017
//! §"Secrets") is stored with its URL and goes when the URL changes; a
//! `bearer` from another build stays in `extra` and is never sent. The satellite group's key (ADR 0026)
//! is bound to the group's id, as a provider key is to its URL. The dashboard
//! password's hash, session key and token digests (ADR 0029) are one more
//! table; this crate only carries them, `pinnad` interprets them.

use std::{collections::BTreeMap, fmt};

use pinna_http::Secret;
use pinna_mcp::McpCredential;
use serde::{Deserialize, Serialize};

/// The plain-string representation written to `secrets.toml`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsFile {
    pub connections: BTreeMap<String, ConnectionFile>,
    pub mcp: BTreeMap<String, McpFile>,
    /// The calendar accounts' addresses and passwords (ADR 0044).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub calendars: BTreeMap<String, CalendarFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupKeyFile>,
    /// The satellite's TLS key for its group (ADR 0041). It stays when the
    /// satellite leaves a group, so the key hash it was known by is kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsKeyFile>,
    /// The dashboard password and tokens (ADR 0029). An image from before it
    /// keeps the table in `extra` and doesn't check it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<DashboardFile>,
    /// Keys written by a newer image survive a rollback and roll-forward.
    #[serde(flatten)]
    pub extra: toml::Table,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionFile {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpFile {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<McpCredentialFile>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// A calendar account's address, and for CalDAV the user name and password,
/// which belongs to the address and user name it was entered for.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalendarFile {
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// An MCP server's credential as `secrets.toml` holds it. A kind this image
/// doesn't know, or one it would refuse, is kept as it is and not sent.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpCredentialFile {
    /// `bearer`, `basic` or `header`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl McpCredentialFile {
    fn credential(&self) -> Option<McpCredential> {
        let field = |f: &Option<String>| f.as_deref().unwrap_or_default().to_owned();
        match self.kind.as_str() {
            "bearer" => McpCredential::bearer(&field(&self.token)).ok(),
            "basic" => McpCredential::basic(&field(&self.user), &field(&self.password)).ok(),
            "header" => McpCredential::header(&field(&self.name), &field(&self.value)).ok(),
            _ => None,
        }
    }
}

impl From<&McpCredential> for McpCredentialFile {
    fn from(credential: &McpCredential) -> Self {
        let text = |s: &str| Some(s.to_owned());
        match credential {
            McpCredential::Bearer { token } => Self {
                kind: "bearer".into(),
                token: text(token.expose()),
                ..Self::default()
            },
            McpCredential::Basic { user, password } => Self {
                kind: "basic".into(),
                user: text(user),
                password: text(password.expose()),
                ..Self::default()
            },
            McpCredential::Header { name, value } => Self {
                kind: "header".into(),
                name: text(name),
                value: text(value.expose()),
                ..Self::default()
            },
        }
    }
}

/// The satellite group's key and the id of the group it belongs to.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupKeyFile {
    pub id: String,
    /// The 32 bytes, in standard base64.
    pub key: String,
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// The satellite's TLS key as `secrets.toml` holds it: PKCS#8, in standard
/// base64.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TlsKeyFile {
    pub key: String,
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl fmt::Debug for TlsKeyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsKeyFile")
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// The dashboard's credentials as `secrets.toml` holds them (ADR 0029). Binary
/// values are standard base64; the tokens are kept only as SHA-256 digests in
/// lowercase hex. Every field defaults, so a table that lost one still reads.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DashboardFile {
    /// PBKDF2-HMAC-SHA256 output of the password; empty while no password is set.
    pub hash: String,
    /// The 16-byte salt.
    pub salt: String,
    /// PBKDF2 iterations the hash was made with.
    pub iterations: u32,
    /// The 32-byte key the session cookies are signed with.
    pub session_key: String,
    pub metrics_sha256: String,
    pub metrics_last4: String,
    pub agent_sha256: String,
    pub agent_last4: String,
    /// The owner chose "Leave it open".
    pub left_open: bool,
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl DashboardFile {
    /// Nothing stored: the table can be left out of the file.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl fmt::Debug for DashboardFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashboardFile")
            .field("password", &!self.hash.is_empty())
            .field("left_open", &self.left_open)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for SecretsFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretsFile")
            .field("connections", &self.connections)
            .field("mcp", &self.mcp)
            .field("group", &self.group)
            .field("dashboard", &self.dashboard)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for GroupKeyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupKeyFile")
            .field("id", &self.id)
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ConnectionFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionFile")
            .field("url", &self.url)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for McpFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpFile")
            .field("url", &"<redacted>")
            .field("credential", &self.credential.as_ref().map(|c| &c.kind))
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for CalendarFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalendarFile")
            .field("url", &"<redacted>")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for McpCredentialFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpCredentialFile")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default)]
struct Connection {
    url: String,
    key: Option<Secret>,
    extra: toml::Table,
}

#[derive(Clone)]
struct Mcp {
    url: Secret,
    /// What `secrets.toml` holds, written back as it is.
    credential_file: Option<McpCredentialFile>,
    /// The credential sent, when this image can use the stored one.
    credential: Option<McpCredential>,
    extra: toml::Table,
}

impl Default for Mcp {
    fn default() -> Self {
        Self {
            url: Secret::new(""),
            credential_file: None,
            credential: None,
            extra: toml::Table::new(),
        }
    }
}

#[derive(Clone)]
struct CalendarSecret {
    url: Secret,
    user: String,
    password: Option<Secret>,
    extra: toml::Table,
}

#[derive(Clone)]
struct GroupKey {
    id: String,
    key: Secret,
    extra: toml::Table,
}

/// Provider credentials in memory. A connection key is returned only for the
/// exact URL it was entered with, and the group's key only for its group.
#[derive(Clone, Default)]
pub struct Secrets {
    connections: BTreeMap<String, Connection>,
    mcp: BTreeMap<String, Mcp>,
    calendars: BTreeMap<String, CalendarSecret>,
    group: Option<GroupKey>,
    tls: Option<Secret>,
    dashboard: Option<DashboardFile>,
    extra: toml::Table,
}

impl Secrets {
    pub fn key_for(&self, connection: &str, current_url: &str) -> Option<&Secret> {
        let connection = self.connections.get(connection)?;
        if connection.url != current_url {
            return None;
        }
        connection.key.as_ref()
    }

    /// Store a key together with the URL it was entered for.
    pub fn set_key(&mut self, connection: impl Into<String>, url: impl Into<String>, key: Secret) {
        let connection = self.connections.entry(connection.into()).or_default();
        connection.url = url.into();
        connection.key = Some(key);
    }

    /// Remove a connection's URL and key, for example after its URL changes.
    pub fn clear(&mut self, connection: &str) {
        self.connections.remove(connection);
    }

    pub fn last4(&self, connection: &str) -> Option<String> {
        Some(self.connections.get(connection)?.key.as_ref()?.last4())
    }

    /// Store an MCP server's address. A different address drops its
    /// credential, which belongs to the address it was entered for.
    pub fn set_mcp(&mut self, id: impl Into<String>, url: Secret) {
        let server = self.mcp.entry(id.into()).or_default();
        if server.url != url {
            server.credential_file = None;
            server.credential = None;
        }
        server.url = url;
    }

    /// Store or remove the credential of a server whose address is stored.
    pub fn set_mcp_credential(&mut self, id: &str, credential: Option<McpCredential>) {
        if let Some(server) = self.mcp.get_mut(id) {
            server.credential_file = credential.as_ref().map(McpCredentialFile::from);
            server.credential = credential;
        }
    }

    /// The credential sent to an MCP server, if it has one this image can use.
    pub fn mcp_credential(&self, id: &str) -> Option<&McpCredential> {
        self.mcp.get(id)?.credential.as_ref()
    }

    /// An MCP server's address. It remains a secret and is never part of a
    /// dashboard view.
    pub fn mcp(&self, id: &str) -> Option<&Secret> {
        Some(&self.mcp.get(id)?.url)
    }

    pub fn clear_mcp(&mut self, id: &str) {
        self.mcp.remove(id);
    }

    /// The address is plain http, so a credential crosses the network
    /// unencrypted. The dashboard says so; the scheme isn't secret.
    pub fn mcp_plain_http(&self, id: &str) -> bool {
        self.mcp.get(id).is_some_and(|server| {
            url::Url::parse(server.url.expose()).is_ok_and(|url| url.scheme() == "http")
        })
    }

    /// The only MCP location metadata exposed to the dashboard.
    pub fn mcp_host(&self, id: &str) -> Option<String> {
        host_of(self.mcp.get(id)?.url.expose())
    }

    /// Store a calendar account's address and user name. A different address
    /// or user name drops the password, which belongs to the ones it was
    /// entered for.
    pub fn set_calendar(&mut self, id: impl Into<String>, url: Secret, user: &str) {
        let id = id.into();
        match self.calendars.get_mut(&id) {
            Some(stored) => {
                if stored.url != url || stored.user != user {
                    stored.password = None;
                }
                stored.url = url;
                user.clone_into(&mut stored.user);
            }
            None => {
                self.calendars.insert(
                    id,
                    CalendarSecret {
                        url,
                        user: user.to_owned(),
                        password: None,
                        extra: toml::Table::new(),
                    },
                );
            }
        }
    }

    /// Store the password of an account whose address is stored.
    pub fn set_calendar_password(&mut self, id: &str, password: Secret) {
        if let Some(stored) = self.calendars.get_mut(id) {
            stored.password = Some(password);
        }
    }

    /// A calendar account's address. It remains a secret and is never part
    /// of a dashboard view.
    pub fn calendar_url(&self, id: &str) -> Option<&Secret> {
        Some(&self.calendars.get(id)?.url)
    }

    /// A CalDAV account's user name and password, for the address they were
    /// entered with.
    pub fn calendar_sign_in(&self, id: &str) -> Option<(&str, &Secret)> {
        let stored = self.calendars.get(id)?;
        Some((stored.user.as_str(), stored.password.as_ref()?))
    }

    pub fn clear_calendar(&mut self, id: &str) {
        self.calendars.remove(id);
    }

    /// The only part of a calendar account's address the dashboard shows.
    pub fn calendar_host(&self, id: &str) -> Option<String> {
        host_of(self.calendars.get(id)?.url.expose())
    }

    /// The address is plain http, so the password crosses the network
    /// unencrypted.
    pub fn calendar_plain_http(&self, id: &str) -> bool {
        self.calendars.get(id).is_some_and(|stored| {
            url::Url::parse(stored.url.expose()).is_ok_and(|url| url.scheme() == "http")
        })
    }

    /// The satellite group's key, only for the group it was stored with: a
    /// crash between writing `secrets.toml` and `standalone.toml` can leave
    /// a key without its group, never another group's key.
    pub fn group_key(&self, id: &str) -> Option<&Secret> {
        let group = self.group.as_ref()?;
        (!id.is_empty() && group.id == id).then_some(&group.key)
    }

    /// Store the group's key with the group's id. There is one group at a
    /// time, so it replaces any other.
    pub fn set_group_key(&mut self, id: impl Into<String>, key: Secret) {
        self.group = Some(GroupKey {
            id: id.into(),
            key,
            extra: toml::Table::new(),
        });
    }

    pub fn clear_group_key(&mut self) {
        self.group = None;
    }

    /// The satellite's TLS key (ADR 0041), kept whatever the group is.
    pub fn tls_key(&self) -> Option<&Secret> {
        self.tls.as_ref()
    }

    pub fn set_tls_key(&mut self, key: Secret) {
        self.tls = Some(key);
    }

    /// The dashboard's credentials (ADR 0029), if any are stored.
    pub fn dashboard(&self) -> Option<&DashboardFile> {
        self.dashboard.as_ref()
    }

    /// Store the dashboard's credentials; an empty set removes the table.
    pub fn set_dashboard(&mut self, dashboard: DashboardFile) {
        self.dashboard = (!dashboard.is_empty()).then_some(dashboard);
    }

    pub fn to_file(&self) -> SecretsFile {
        SecretsFile::from(self)
    }
}

/// An address's host, with its port when it has one.
fn host_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("connections", &self.connections.len())
            .field("mcp", &self.mcp.len())
            .field("calendars", &self.calendars.len())
            .field("group", &self.group.as_ref().map(|g| &g.id))
            .field("tls", &self.tls.is_some())
            .field("dashboard", &self.dashboard)
            .finish_non_exhaustive()
    }
}

impl From<SecretsFile> for Secrets {
    fn from(file: SecretsFile) -> Self {
        Self {
            connections: file
                .connections
                .into_iter()
                .map(|(id, connection)| {
                    (
                        id,
                        Connection {
                            url: connection.url,
                            key: connection.key.map(Secret::new),
                            extra: connection.extra,
                        },
                    )
                })
                .collect(),
            mcp: file
                .mcp
                .into_iter()
                .map(|(id, server)| {
                    (
                        id,
                        Mcp {
                            url: Secret::new(server.url),
                            credential: server
                                .credential
                                .as_ref()
                                .and_then(McpCredentialFile::credential),
                            credential_file: server.credential,
                            extra: server.extra,
                        },
                    )
                })
                .collect(),
            calendars: file
                .calendars
                .into_iter()
                .map(|(id, stored)| {
                    (
                        id,
                        CalendarSecret {
                            url: Secret::new(stored.url),
                            user: stored.user,
                            password: stored.password.map(Secret::new),
                            extra: stored.extra,
                        },
                    )
                })
                .collect(),
            group: file.group.map(|group| GroupKey {
                id: group.id,
                key: Secret::new(group.key),
                extra: group.extra,
            }),
            tls: file.tls.map(|tls| Secret::new(tls.key)),
            dashboard: file.dashboard,
            extra: file.extra,
        }
    }
}

impl From<&Secrets> for SecretsFile {
    fn from(secrets: &Secrets) -> Self {
        Self {
            connections: secrets
                .connections
                .iter()
                .map(|(id, connection)| {
                    (
                        id.clone(),
                        ConnectionFile {
                            url: connection.url.clone(),
                            key: connection.key.as_ref().map(|key| key.expose().to_owned()),
                            extra: connection.extra.clone(),
                        },
                    )
                })
                .collect(),
            mcp: secrets
                .mcp
                .iter()
                .map(|(id, server)| {
                    (
                        id.clone(),
                        McpFile {
                            url: server.url.expose().to_owned(),
                            credential: server.credential_file.clone(),
                            extra: server.extra.clone(),
                        },
                    )
                })
                .collect(),
            calendars: secrets
                .calendars
                .iter()
                .map(|(id, stored)| {
                    (
                        id.clone(),
                        CalendarFile {
                            url: stored.url.expose().to_owned(),
                            user: stored.user.clone(),
                            password: stored.password.as_ref().map(|p| p.expose().to_owned()),
                            extra: stored.extra.clone(),
                        },
                    )
                })
                .collect(),
            group: secrets.group.as_ref().map(|group| GroupKeyFile {
                id: group.id.clone(),
                key: group.key.expose().to_owned(),
                extra: group.extra.clone(),
            }),
            tls: secrets.tls.as_ref().map(|key| TlsKeyFile {
                key: key.expose().to_owned(),
                extra: toml::Table::new(),
            }),
            dashboard: secrets.dashboard.clone(),
            extra: secrets.extra.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_password_belongs_to_its_address_and_user() {
        let mut secrets = Secrets::default();
        let url = Secret::new("https://caldav.icloud.com");
        secrets.set_calendar("cal-1", url.clone(), "anna@example.com");
        secrets.set_calendar_password("cal-1", Secret::new("abcd-efgh-ijkl-mnop"));
        assert_eq!(
            secrets
                .calendar_sign_in("cal-1")
                .map(|(u, p)| (u, p.expose())),
            Some(("anna@example.com", "abcd-efgh-ijkl-mnop"))
        );
        // The same address and user keep it.
        secrets.set_calendar("cal-1", url.clone(), "anna@example.com");
        assert!(secrets.calendar_sign_in("cal-1").is_some());
        // Another user drops it, as another address does.
        secrets.set_calendar("cal-1", url.clone(), "ben@example.com");
        assert!(secrets.calendar_sign_in("cal-1").is_none());
        secrets.set_calendar_password("cal-1", Secret::new("pw"));
        secrets.set_calendar(
            "cal-1",
            Secret::new("https://other.example"),
            "ben@example.com",
        );
        assert!(secrets.calendar_sign_in("cal-1").is_none());
        assert_eq!(
            secrets.calendar_host("cal-1").as_deref(),
            Some("other.example")
        );
        let back = Secrets::from(secrets.to_file());
        assert_eq!(back.to_file(), secrets.to_file());
        assert!(!format!("{:?}", secrets.to_file()).contains("other.example"));
    }

    #[test]
    fn a_key_is_bound_to_the_url_it_was_entered_for() {
        let mut secrets = Secrets::default();
        secrets.set_key(
            "openai",
            "https://api.openai.com/v1",
            Secret::new("sk-abcd12345678"),
        );
        assert_eq!(
            secrets
                .key_for("openai", "https://api.openai.com/v1")
                .unwrap()
                .expose(),
            "sk-abcd12345678"
        );
        assert_eq!(secrets.last4("openai").as_deref(), Some("5678"));
        assert!(
            secrets
                .key_for("openai", "https://attacker.example/v1")
                .is_none()
        );
        assert!(
            secrets
                .key_for("missing", "https://api.openai.com/v1")
                .is_none()
        );

        secrets.clear("openai");
        assert!(secrets.last4("openai").is_none());
        assert!(
            secrets
                .key_for("openai", "https://api.openai.com/v1")
                .is_none()
        );
    }

    #[test]
    fn debug_output_contains_no_secrets() {
        let mut secrets = Secrets::default();
        secrets.set_key("one", "https://one.example/v1", Secret::new("key-material"));
        secrets.set_mcp("home", Secret::new("https://mcp.example/private-token"));
        secrets.set_group_key(
            "00112233445566778899aabbccddeeff",
            Secret::new("group-key-b64"),
        );
        let debug = format!("{secrets:?}");
        for secret in [
            "key-material",
            "https://mcp.example/private-token",
            "private-token",
            "group-key-b64",
        ] {
            assert!(!debug.contains(secret), "{debug}");
        }

        let file_debug = format!("{:?}", secrets.to_file());
        assert!(!file_debug.contains("key-material"));
        assert!(!file_debug.contains("private-token"));
        assert!(!file_debug.contains("group-key-b64"), "{file_debug}");
        // The group's id isn't secret: it tells groups apart.
        assert!(file_debug.contains("00112233445566778899aabbccddeeff"));
    }

    #[test]
    fn an_mcp_credential_is_bound_to_the_url_it_was_entered_for() {
        let mut secrets = Secrets::default();
        let url = Secret::new("https://mcp.example/mcp");
        // Nothing to bind to before the address is stored.
        secrets.set_mcp_credential("home", Some(McpCredential::bearer("tok-1234").unwrap()));
        assert!(secrets.mcp("home").is_none());

        secrets.set_mcp("home", url.clone());
        let token = McpCredential::bearer("tok-000000001234").unwrap();
        assert!(!secrets.mcp_plain_http("home"));
        secrets.set_mcp_credential("home", Some(token.clone()));
        secrets.set_mcp("home", url.clone());
        assert_eq!(
            secrets.mcp_credential("home"),
            Some(&token),
            "the same address keeps it"
        );

        secrets.set_mcp("home", Secret::new("HTTP://elsewhere.example/mcp"));
        assert!(secrets.mcp_credential("home").is_none());
        assert!(secrets.mcp_plain_http("home"));
        assert!(!secrets.mcp_plain_http("missing"));
        assert!(secrets.to_file().mcp["home"].credential.is_none());

        secrets.set_mcp_credential("home", Some(McpCredential::basic("me", "pw").unwrap()));
        secrets.set_mcp_credential("home", None);
        assert!(secrets.mcp_credential("home").is_none());
        assert!(secrets.to_file().mcp["home"].credential.is_none());
    }

    #[test]
    fn mcp_credentials_round_trip_and_unusable_ones_stay_unsent() {
        let text = r#"
[mcp.bearer]
url = "https://one.example/mcp"
bearer = "stale-from-another-build"
[mcp.bearer.credential]
kind = "bearer"
token = "tok-1234"

[mcp.basic]
url = "https://two.example/mcp"
[mcp.basic.credential]
kind = "basic"
user = "me"
password = " pw "

[mcp.header]
url = "https://three.example/mcp"
[mcp.header.credential]
kind = "header"
name = "X-API-Key"
value = "k-5678"
future_credential_key = 1

[mcp.future]
url = "https://four.example/mcp"
[mcp.future.credential]
kind = "oauth"
refresh = "r-0000"

[mcp.refused]
url = "https://five.example/mcp"
[mcp.refused.credential]
kind = "header"
name = "Host"
value = "evil.example"

[mcp.plain]
url = "https://six.example/mcp"
bearer = "stale-from-another-build"
"#;
        let file: SecretsFile = toml::from_str(text).unwrap();
        let secrets = Secrets::from(file.clone());
        assert_eq!(
            secrets.mcp_credential("bearer"),
            Some(&McpCredential::bearer("tok-1234").unwrap())
        );
        assert_eq!(
            secrets.mcp_credential("basic"),
            Some(&McpCredential::basic("me", " pw ").unwrap())
        );
        assert_eq!(
            secrets.mcp_credential("header"),
            Some(&McpCredential::header("X-API-Key", "k-5678").unwrap())
        );
        for unusable in ["future", "refused", "plain"] {
            assert!(secrets.mcp_credential(unusable).is_none(), "{unusable}");
        }
        let encoded = toml::to_string(&secrets.to_file()).unwrap();
        let decoded: SecretsFile = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded, file, "{encoded}");

        let debug = format!("{secrets:?} {:?}", secrets.to_file());
        for secret in ["tok-1234", " pw ", "k-5678", "r-0000", "evil.example"] {
            assert!(!debug.contains(secret), "{debug}");
        }
    }

    #[test]
    fn the_group_key_is_bound_to_its_group() {
        const ID: &str = "00112233445566778899aabbccddeeff";
        let mut secrets = Secrets::default();
        assert!(secrets.group_key(ID).is_none());
        secrets.set_group_key(ID, Secret::new("k1"));
        assert_eq!(secrets.group_key(ID).unwrap().expose(), "k1");
        assert!(
            secrets
                .group_key("ffeeddccbbaa99887766554433221100")
                .is_none()
        );
        assert!(secrets.group_key("").is_none());

        // One group at a time.
        secrets.set_group_key("ffeeddccbbaa99887766554433221100", Secret::new("k2"));
        assert!(secrets.group_key(ID).is_none());
        secrets.clear_group_key();
        assert!(
            secrets
                .group_key("ffeeddccbbaa99887766554433221100")
                .is_none()
        );
        assert!(secrets.to_file().group.is_none());
    }

    #[test]
    fn the_dashboard_table_round_trips_and_is_never_shown() {
        let text = r#"
[dashboard]
hash = "aGFzaA=="
salt = "c2FsdA=="
iterations = 100000
session_key = "a2V5"
agent_sha256 = "ab12"
agent_last4 = "wxyz"
left_open = false
future_dashboard_key = 5
"#;
        let secrets = Secrets::from(toml::from_str::<SecretsFile>(text).unwrap());
        let dashboard = secrets.dashboard().unwrap();
        assert_eq!(dashboard.iterations, 100_000);
        assert_eq!(dashboard.agent_last4, "wxyz");
        assert!(
            dashboard.metrics_sha256.is_empty(),
            "missing fields default"
        );
        let again = toml::to_string(&secrets.to_file()).unwrap();
        assert!(again.contains("future_dashboard_key = 5"), "{again}");
        let debug = format!("{secrets:?} {:?}", secrets.to_file());
        for secret in ["aGFzaA==", "c2FsdA==", "a2V5", "ab12"] {
            assert!(!debug.contains(secret), "{debug}");
        }

        // Nothing stored leaves the table out of the file.
        let mut empty = Secrets::default();
        empty.set_dashboard(DashboardFile::default());
        assert!(
            !toml::to_string(&empty.to_file())
                .unwrap()
                .contains("dashboard")
        );
    }

    #[test]
    fn toml_round_trip_preserves_credentials_and_unknown_keys() {
        let text = r#"
future_top_level = 9

[connections.openai]
url = "https://api.openai.com/v1"
key = "sk-secret"
future_connection_key = 7

[mcp.home]
url = "https://mcp.example:8443/private-token"
bearer = "bearer-secret"
future_mcp_key = "kept"

[group]
id = "00112233445566778899aabbccddeeff"
key = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
future_group_key = 3
"#;
        let file: SecretsFile = toml::from_str(text).unwrap();
        let secrets = Secrets::from(file.clone());
        assert_eq!(
            secrets.mcp_host("home").as_deref(),
            Some("mcp.example:8443")
        );
        let url = secrets.mcp("home").unwrap();
        assert_eq!(url.expose(), "https://mcp.example:8443/private-token");

        let encoded = toml::to_string(&secrets.to_file()).unwrap();
        let decoded: SecretsFile = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded, file);
        assert_eq!(
            decoded.extra.get("future_top_level").unwrap().as_integer(),
            Some(9)
        );
        assert_eq!(
            decoded.connections["openai"].extra["future_connection_key"].as_integer(),
            Some(7)
        );
        assert_eq!(
            decoded.mcp["home"].extra["future_mcp_key"].as_str(),
            Some("kept")
        );
        assert_eq!(
            secrets
                .group_key("00112233445566778899aabbccddeeff")
                .unwrap()
                .expose(),
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
        );
        assert_eq!(
            decoded.group.as_ref().unwrap().extra["future_group_key"].as_integer(),
            Some(3)
        );
    }

    #[test]
    fn an_empty_file_has_no_secrets() {
        let file: SecretsFile = toml::from_str("").unwrap();
        assert!(file.connections.is_empty());
        assert!(file.mcp.is_empty());
        assert!(file.group.is_none());
        let secrets = Secrets::from(file);
        assert!(secrets.last4("missing").is_none());
        assert!(secrets.mcp("missing").is_none());
    }
}
