//! The group as this satellite keeps it across restarts (ADR 0026): the
//! switches, the id and the member list in `standalone.toml`, the key in
//! `secrets.toml`. The standalone service owns both files and publishes this
//! on `AssistLive` after every commit.
//!
//! A group is only a group with all of its parts: the switch on, an id, and
//! a key stored for that id. The key is written before the id and removed
//! before it, so a crash between the two writes leaves a key without its
//! group or an id without its key, and either reads as in no group.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pinna_assist::config::{GroupConfig, GroupMember, RoomConfig};
use pinna_assist::secrets::Secrets;
use pinna_http::Secret;

use super::model::{Member, merge};
use super::seal::{self, Key};
use super::tls::{Identity, KeyHash};
use crate::monitor::tap::Mode as RoomMode;

/// The group's part of the standalone configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Persisted {
    /// The *Satellite group* switch.
    pub on: bool,
    /// The *Control from the group* switch.
    pub control: bool,
    /// The *Answer once in the group* switch (ADR 0026).
    pub answer_once: bool,
    /// The *Share notes in the group* switch (ADR 0043).
    pub share_notes: bool,
    /// The group this satellite is in; `None` in no group, and always while
    /// the switch is off.
    pub joined: Option<Joined>,
    /// The satellite's own TLS key (ADR 0041). Kept whatever the group is:
    /// its key hash is what the other members know it by.
    pub tls: Option<Identity>,
    /// The room this satellite plays (ADR 0046). Only in a group: it ends
    /// with the group.
    pub room: Option<Room>,
}

/// The room this satellite plays, as it is saved (ADR 0046).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    /// The member's MAC, in lowercase colon form.
    pub mac: String,
    /// The mode the listener asked for.
    pub mode: RoomMode,
}

impl Default for Persisted {
    fn default() -> Self {
        Self {
            on: false,
            control: true,
            answer_once: true,
            share_notes: false,
            joined: None,
            tls: None,
            room: None,
        }
    }
}

/// A group this satellite is in. Its Debug output names the key only as
/// redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// 32 lowercase hex digits.
    pub id: String,
    pub key: Key,
    /// Sorted by MAC, one entry per MAC, this satellite's included. Removed
    /// entries stay, so a removal reaches the members that missed it.
    pub members: Vec<Member>,
}

impl Joined {
    /// A new group of this satellite and `other`: a new id and key from the
    /// secure random generator, and both entries at their first version.
    pub fn start(own: Member, other: Member) -> anyhow::Result<Self> {
        let first = |m: Member| Member {
            version: 1,
            removed: false,
            ..m
        };
        Ok(Self {
            id: seal::new_id()?,
            key: Key::new(seal::new_key()?),
            members: merge(&[], &[first(own), first(other)]).members,
        })
    }
}

impl Persisted {
    /// What the mDNS record says (ADR 0026): `None` without the `group` key
    /// while the switch is off, `Some("")` while it is on in no group, and
    /// the group's id otherwise.
    pub fn record(&self) -> Option<String> {
        self.on.then(|| {
            self.joined
                .as_ref()
                .map(|joined| joined.id.clone())
                .unwrap_or_default()
        })
    }

    /// The group as the two files hold it. A member list from disk goes
    /// through [`merge`], so it is sorted and has no entry without a MAC.
    pub fn read(config: &GroupConfig, members: &[GroupMember], secrets: &Secrets) -> Self {
        let id = config.id.as_str();
        let key = secrets
            .group_key(id)
            .and_then(|key| Key::from_base64(key.expose()));
        let joined = match key {
            Some(key) if config.on && seal::is_id(id) => Some(Joined {
                id: id.to_owned(),
                key,
                members: merge(&[], &members.iter().map(from_file).collect::<Vec<_>>()).members,
            }),
            _ => None,
        };
        let tls = secrets
            .tls_key()
            .and_then(|key| STANDARD.decode(key.expose()).ok())
            .and_then(|pkcs8| Identity::from_pkcs8(&pkcs8).ok());
        let room = joined
            .as_ref()
            .and(config.room.as_ref())
            .and_then(room_from_file);
        Self {
            on: config.on,
            control: config.control,
            answer_once: config.answer_once,
            share_notes: config.share_notes,
            joined,
            tls,
            room,
        }
    }

    /// Write the group into the two files' forms. A group that ended takes
    /// its id, its members and its key along.
    pub fn write(
        &self,
        config: &mut GroupConfig,
        members: &mut Vec<GroupMember>,
        secrets: &mut Secrets,
    ) {
        config.on = self.on;
        config.control = self.control;
        config.answer_once = self.answer_once;
        config.share_notes = self.share_notes;
        // A room belongs to the group it was played in: another group, or
        // none, takes it away.
        let same_group = self.joined.as_ref().is_some_and(|j| j.id == config.id);
        config.room = match &self.room {
            Some(room) if same_group => Some(RoomConfig {
                mac: room.mac.clone(),
                mode: room_to_file(room.mode).to_owned(),
            }),
            _ => None,
        };
        // Kept as it is when there is none: leaving a group keeps the key.
        if let Some(tls) = &self.tls {
            let encoded = STANDARD.encode(tls.pkcs8());
            if secrets.tls_key().map(Secret::expose) != Some(encoded.as_str()) {
                secrets.set_tls_key(Secret::new(encoded));
            }
        }
        match &self.joined {
            Some(joined) => {
                config.id.clone_from(&joined.id);
                *members = joined.members.iter().map(to_file).collect();
                let key = joined.key.to_base64();
                // Unchanged, it keeps what a newer image stored beside it.
                if secrets.group_key(&joined.id).map(Secret::expose) != Some(key.as_str()) {
                    secrets.set_group_key(&joined.id, Secret::new(key));
                }
            }
            None => {
                config.id.clear();
                members.clear();
                secrets.clear_group_key();
            }
        }
    }
}

/// The saved room, if its mode is one this image knows.
fn room_from_file(room: &RoomConfig) -> Option<Room> {
    let mode = match room.mode.as_str() {
        "on_noise" => RoomMode::OnNoise,
        "always" => RoomMode::Always,
        _ => return None,
    };
    Some(Room {
        mac: room.mac.clone(),
        mode,
    })
}

fn room_to_file(mode: RoomMode) -> &'static str {
    match mode {
        RoomMode::OnNoise => "on_noise",
        RoomMode::Always => "always",
    }
}

fn from_file(m: &GroupMember) -> Member {
    Member {
        mac: m.mac.clone(),
        name: m.name.clone(),
        version: m.version,
        removed: m.removed,
        key_hash: m.key_hash.as_deref().and_then(unhex),
    }
}

fn to_file(m: &Member) -> GroupMember {
    GroupMember {
        mac: m.mac.clone(),
        name: m.name.clone(),
        version: m.version,
        removed: m.removed,
        key_hash: m.key_hash.as_ref().map(hex),
    }
}

/// A key hash as `standalone.toml` writes it: 64 lowercase hex digits.
fn hex(hash: &KeyHash) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The key hash of 64 hex digits, in any case. `None` for anything else, so
/// an entry with a damaged hash reads as one without, and is pinned again.
fn unhex(text: &str) -> Option<KeyHash> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut hash = [0u8; 32];
    for (byte, pair) in hash.iter_mut().zip(bytes.chunks(2)) {
        let digits = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00112233445566778899aabbccddeeff";
    const OWN: &str = "02:00:00:00:00:01";
    const B: &str = "02:00:00:00:00:02";

    fn m(mac: &str, name: &str, version: u64, removed: bool) -> Member {
        Member {
            key_hash: None,
            mac: mac.into(),
            name: name.into(),
            version,
            removed,
        }
    }

    fn key() -> Key {
        Key::new(std::array::from_fn(|i| i as u8))
    }

    fn joined() -> Joined {
        Joined {
            id: ID.into(),
            key: key(),
            members: vec![m(OWN, "Hall", 1, false), m(B, "Kitchen", 2, false)],
        }
    }

    fn written(group: &Persisted) -> (GroupConfig, Vec<GroupMember>, Secrets) {
        let mut files = (GroupConfig::default(), Vec::new(), Secrets::default());
        group.write(&mut files.0, &mut files.1, &mut files.2);
        files
    }

    #[test]
    fn a_group_round_trips_through_its_files() {
        let group = Persisted {
            room: None,
            tls: None,
            on: true,
            control: false,
            answer_once: true,
            share_notes: true,
            joined: Some(joined()),
        };
        let (config, members, secrets) = written(&group);
        assert_eq!(config.id, ID);
        assert!(config.on);
        assert!(!config.control);
        assert_eq!(members.len(), 2);
        assert!(secrets.group_key(ID).is_some());
        assert_eq!(Persisted::read(&config, &members, &secrets), group);
    }

    #[test]
    fn the_record_says_off_in_no_group_or_the_id() {
        let mut group = Persisted::default();
        assert_eq!(group.record(), None);
        group.on = true;
        assert_eq!(group.record(), Some(String::new()));
        group.joined = Some(joined());
        assert_eq!(group.record(), Some(ID.to_owned()));
    }

    #[test]
    fn a_group_missing_any_part_reads_as_no_group() {
        let on = Persisted {
            room: None,
            tls: None,
            on: true,
            control: true,
            answer_once: true,
            share_notes: true,
            joined: Some(joined()),
        };
        let (config, members, secrets) = written(&on);

        // The key without its id: a crash after writing secrets.toml.
        let without_id = GroupConfig {
            id: String::new(),
            ..config.clone()
        };
        let read = Persisted::read(&without_id, &members, &secrets);
        assert!(read.on && read.joined.is_none());
        assert_eq!(read.record(), Some(String::new()));

        // The id without its key: a crash after removing the key.
        let read = Persisted::read(&config, &members, &Secrets::default());
        assert!(read.joined.is_none());

        // Another group's key.
        let mut other = Secrets::default();
        other.set_group_key(
            "ffeeddccbbaa99887766554433221100",
            secrets.group_key(ID).unwrap().clone(),
        );
        assert!(Persisted::read(&config, &members, &other).joined.is_none());

        // A key that isn't 32 bytes.
        let mut short = Secrets::default();
        short.set_group_key(ID, Secret::new("AAECAw=="));
        assert!(Persisted::read(&config, &members, &short).joined.is_none());

        // An id that isn't one.
        let mut upper = secrets.clone();
        upper.set_group_key(ID.to_uppercase(), secrets.group_key(ID).unwrap().clone());
        let config_upper = GroupConfig {
            id: ID.to_uppercase(),
            ..config.clone()
        };
        assert!(
            Persisted::read(&config_upper, &members, &upper)
                .joined
                .is_none()
        );

        // The switch off.
        let off = GroupConfig {
            on: false,
            ..config.clone()
        };
        let read = Persisted::read(&off, &members, &secrets);
        assert!(read.joined.is_none());
        assert_eq!(read.record(), None);
    }

    #[test]
    fn members_from_disk_are_sorted_and_need_a_mac() {
        let (config, _, secrets) = written(&Persisted {
            room: None,
            tls: None,
            on: true,
            control: true,
            answer_once: true,
            share_notes: true,
            joined: Some(joined()),
        });
        let members = [
            to_file(&m(B, "Kitchen", 2, false)),
            to_file(&m("", "Nobody", 1, false)),
            to_file(&m("02-00-00-00-00-01", "Hall", 1, false)),
        ];
        let read = Persisted::read(&config, &members, &secrets);
        assert_eq!(read.joined.unwrap().members, joined().members);
    }

    #[test]
    fn a_group_that_ended_takes_its_id_members_and_key_along() {
        let (mut config, mut members, mut secrets) = written(&Persisted {
            room: None,
            tls: None,
            on: true,
            control: true,
            answer_once: true,
            share_notes: true,
            joined: Some(joined()),
        });
        Persisted {
            room: None,
            tls: None,
            on: true,
            control: true,
            answer_once: true,
            share_notes: true,
            joined: None,
        }
        .write(&mut config, &mut members, &mut secrets);
        assert!(config.id.is_empty());
        assert!(members.is_empty());
        assert!(secrets.to_file().group.is_none());
        assert!(config.on);
    }

    #[test]
    fn a_new_group_has_a_fresh_id_and_key_and_both_entries_at_version_1() {
        let group = Joined::start(m(B, "Kitchen", 0, false), m(OWN, "Hall", 7, true)).unwrap();
        assert!(seal::is_id(&group.id));
        assert_eq!(
            group.members,
            [m(OWN, "Hall", 1, false), m(B, "Kitchen", 1, false)]
        );
        let other = Joined::start(m(B, "Kitchen", 0, false), m(OWN, "Hall", 0, false)).unwrap();
        assert_ne!(group.id, other.id);
        assert_ne!(group.key, other.key);
    }

    #[test]
    fn debug_output_never_shows_the_key() {
        let group = Persisted {
            room: None,
            tls: None,
            on: true,
            control: true,
            answer_once: true,
            share_notes: true,
            joined: Some(joined()),
        };
        let debug = format!("{group:?}");
        assert!(debug.contains(ID), "{debug}");
        assert!(!debug.contains(&key().to_base64()), "{debug}");
        let bytes = format!("{:?}", key().bytes());
        assert!(!debug.contains(&bytes[1..bytes.len() - 1]), "{debug}");
    }
}
