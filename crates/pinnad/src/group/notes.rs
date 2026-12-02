//! The notes for everyone that the satellites of a group share (ADR 0043).
//! A note is known by the satellite that saved it and that satellite's
//! number for it. Only that satellite raises its revision, so a removal or a
//! higher revision is the only way a note changes on another member. A
//! removal is kept for as long as the notes are, so it never comes back.
//!
//! `Shared` is the pure rule: the merge, the duplicates, the digest and the
//! wire form. It does no I/O. `NotesStore` is what the satellite keeps it in,
//! and `group::peer` and `group::exchange` carry it between members.
// The store that merges local changes, removes notes and drops the others'
// is wired in later (ADR 0043); until then only the tests use these.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use futures::future::BoxFuture;
use pinna_api::{NoteSource, PeerNote, PeerNoteRemovals, PeerNotes, PeerSender};
use sha2::{Digest, Sha256};

use super::model::same_mac;

/// The longest text of a note, in characters.
pub const MAX_TEXT: usize = 200;

/// The most notes one message carries; the rest are not read.
pub const MAX_NOTES_IN_MESSAGE: usize = 1_000;

/// A note's identity: the MAC of the satellite that saved it, in lowercase
/// colon form, and that satellite's number for it. Ordered by origin, then
/// number, which is how duplicates are settled.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub origin: String,
    pub id: u64,
}

/// Where a note was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Voice,
    Dashboard,
}

/// A note for everyone as the group shares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedNote {
    pub text: String,
    pub saved_unix_ms: u64,
    pub source: Source,
    pub revision: u64,
}

/// The notes for everyone and the removals, as the group shares them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shared {
    pub notes: BTreeMap<Key, SharedNote>,
    pub removed: BTreeSet<Key>,
}

/// What a merge or a change did to the notes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<Key>,
    pub changed: Vec<Key>,
    pub removed: Vec<Key>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

impl Shared {
    /// Takes another member's notes and removals. A removal wins over any
    /// revision; a removed note never comes back; otherwise the higher
    /// revision wins. Duplicates are settled last, by `dedup`.
    pub fn merge(&mut self, remote: &Shared) -> Changes {
        let mut changes = Changes::default();
        for key in &remote.removed {
            // A removal this satellite didn't know is a change even when it
            // never held the note: it has to be saved, or a member that was
            // off brings the note back.
            if self.removed.insert(key.clone()) {
                self.notes.remove(key);
                changes.removed.push(key.clone());
            }
        }
        for (key, note) in &remote.notes {
            if self.removed.contains(key) {
                continue;
            }
            match self.notes.get(key) {
                None => {
                    self.notes.insert(key.clone(), note.clone());
                    changes.added.push(key.clone());
                }
                Some(held) => {
                    // Equal revisions only differ if a member broke the rule
                    // that only the origin raises one. The greater text wins
                    // so that every member keeps the same one.
                    let take = match note.revision.cmp(&held.revision) {
                        std::cmp::Ordering::Greater => true,
                        std::cmp::Ordering::Equal => note.text > held.text,
                        std::cmp::Ordering::Less => false,
                    };
                    if take {
                        self.notes.insert(key.clone(), note.clone());
                        changes.changed.push(key.clone());
                    }
                }
            }
        }
        changes.removed.extend(self.dedup());
        changes
    }

    /// Keeps one note of each text, ignoring case and spacing: the one with
    /// the smallest key. Every member applies the same rule, so they agree.
    /// Returns the keys removed as duplicates.
    pub fn dedup(&mut self) -> Vec<Key> {
        let mut by_text: BTreeMap<String, Vec<Key>> = BTreeMap::new();
        for (key, note) in &self.notes {
            by_text
                .entry(normalize(&note.text))
                .or_default()
                .push(key.clone());
        }
        let mut removed = Vec::new();
        for keys in by_text.into_values() {
            // The notes are in key order, so the first one is the smallest.
            for key in keys.into_iter().skip(1) {
                self.notes.remove(&key);
                self.removed.insert(key.clone());
                removed.push(key);
            }
        }
        removed
    }

    /// Removes a note for the group. Returns whether a note was held.
    pub fn remove(&mut self, key: &Key) -> bool {
        self.removed.insert(key.clone());
        self.notes.remove(key).is_some()
    }

    /// Drops the notes that other satellites saved, when this satellite
    /// leaves the group. Their removals stay, and they are not removed for
    /// the group. Returns the keys dropped.
    pub fn drop_foreign(&mut self, own: &str) -> Vec<Key> {
        let foreign: Vec<Key> = self
            .notes
            .keys()
            .filter(|key| !same_mac(&key.origin, own))
            .cloned()
            .collect();
        for key in &foreign {
            self.notes.remove(key);
        }
        foreign
    }

    /// The part of the set a push carries: the notes for `keys`, and the
    /// removals among them.
    pub fn only(&self, keys: &[Key]) -> Shared {
        Shared {
            notes: keys
                .iter()
                .filter_map(|key| self.notes.get(key).map(|note| (key.clone(), note.clone())))
                .collect(),
            removed: keys
                .iter()
                .filter(|key| self.removed.contains(key))
                .cloned()
                .collect(),
        }
    }

    /// SHA-256 over a fixed byte form, not the protobuf encoding, since
    /// members may run different versions. The text isn't covered: it
    /// changes only with the revision.
    pub fn digest(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for (key, note) in &self.notes {
            hasher.update(key.origin.as_bytes());
            hasher.update([0]);
            hasher.update(key.id.to_be_bytes());
            hasher.update(note.revision.to_be_bytes());
        }
        hasher.update([0xff]);
        for key in &self.removed {
            hasher.update(key.origin.as_bytes());
            hasher.update([0]);
            hasher.update(key.id.to_be_bytes());
        }
        hasher.finalize().into()
    }

    /// The wire form, sorted by origin and then number, with the removals
    /// grouped by origin.
    pub fn to_wire(&self, sender: PeerSender) -> PeerNotes {
        let notes = self
            .notes
            .iter()
            .map(|(key, note)| PeerNote {
                origin: key.origin.clone(),
                id: key.id,
                revision: note.revision,
                text: note.text.clone(),
                saved_unix_ms: note.saved_unix_ms,
                source: match note.source {
                    Source::Voice => NoteSource::NOTE_SOURCE_VOICE,
                    Source::Dashboard => NoteSource::NOTE_SOURCE_DASHBOARD,
                }
                .into(),
                ..Default::default()
            })
            .collect();
        let mut removed: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for key in &self.removed {
            removed.entry(key.origin.clone()).or_default().push(key.id);
        }
        let removed = removed
            .into_iter()
            .map(|(origin, ids)| PeerNoteRemovals {
                origin,
                ids,
                ..Default::default()
            })
            .collect();
        PeerNotes {
            sender: buffa::MessageField::some(sender),
            notes,
            removed,
            ..Default::default()
        }
    }

    /// Reads the wire form. Entries that are not valid are dropped, not
    /// refused: a bad origin, a zero number, or a text that is empty or over
    /// `MAX_TEXT` characters.
    pub fn from_wire(wire: &PeerNotes) -> Shared {
        let mut shared = Shared::default();
        for note in wire.notes.iter().take(MAX_NOTES_IN_MESSAGE) {
            let Some(origin) = origin_form(&note.origin) else {
                continue;
            };
            let chars = note.text.chars().count();
            if note.id == 0 || chars == 0 || chars > MAX_TEXT {
                continue;
            }
            let source = match note.source.as_known() {
                Some(NoteSource::NOTE_SOURCE_DASHBOARD) => Source::Dashboard,
                _ => Source::Voice,
            };
            shared.notes.insert(
                Key {
                    origin,
                    id: note.id,
                },
                SharedNote {
                    text: note.text.clone(),
                    saved_unix_ms: note.saved_unix_ms,
                    source,
                    revision: note.revision,
                },
            );
        }
        for removal in &wire.removed {
            let Some(origin) = origin_form(&removal.origin) else {
                continue;
            };
            for id in removal.ids.iter().filter(|id| **id != 0) {
                shared.removed.insert(Key {
                    origin: origin.clone(),
                    id: *id,
                });
            }
        }
        shared
    }
}

/// The notes for everyone as the satellite keeps them. The store is written
/// in part C; the group uses it through this trait only.
pub trait NotesStore: Send + Sync {
    /// The notes for everyone and the removals, as the group shares them.
    fn shared(&self) -> Shared;
    /// Merges notes from another member, and saves only if something changed.
    fn merge(&self, remote: Shared) -> BoxFuture<'_, Result<Changes>>;
    /// Drops the notes received from other satellites, when this satellite
    /// leaves the group or sharing is turned off.
    fn drop_foreign(&self) -> BoxFuture<'_, Result<()>>;
}

/// The text as duplicates are compared: lowercase, with runs of whitespace
/// collapsed to one space and the ends trimmed.
fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A MAC in lowercase colon form, when `origin` is six hex pairs separated
/// by colons or dashes.
fn origin_form(origin: &str) -> Option<String> {
    let pairs: Vec<&str> = origin.split([':', '-']).collect();
    if pairs.len() != 6
        || !pairs
            .iter()
            .all(|pair| pair.len() == 2 && pair.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(pairs.join(":").to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "02:00:00:aa:aa:aa";
    const B: &str = "02:00:00:bb:bb:bb";

    fn key(origin: &str, id: u64) -> Key {
        Key {
            origin: origin.into(),
            id,
        }
    }

    fn note(text: &str, revision: u64) -> SharedNote {
        SharedNote {
            text: text.into(),
            saved_unix_ms: 1_000,
            source: Source::Voice,
            revision,
        }
    }

    fn shared(notes: &[(Key, SharedNote)], removed: &[Key]) -> Shared {
        Shared {
            notes: notes.iter().cloned().collect(),
            removed: removed.iter().cloned().collect(),
        }
    }

    #[test]
    fn a_removal_beats_any_revision() {
        let mut local = shared(&[(key(A, 1), note("the key is in the pot", 5))], &[]);
        let remote = shared(&[], &[key(A, 1)]);
        let changes = local.merge(&remote);
        assert!(local.notes.is_empty());
        assert_eq!(changes.removed, vec![key(A, 1)]);

        let stale = shared(&[(key(A, 1), note("the key is in the pot", 9))], &[]);
        assert!(local.merge(&stale).added.is_empty());
        assert!(local.notes.is_empty());
    }

    #[test]
    fn a_removal_of_a_note_never_held_is_a_change_once() {
        let mut local = Shared::default();
        let remote = shared(&[], &[key(A, 4)]);
        assert_eq!(local.merge(&remote).removed, vec![key(A, 4)]);
        assert!(local.removed.contains(&key(A, 4)));
        assert!(local.merge(&remote).is_empty());
    }

    #[test]
    fn a_higher_revision_wins() {
        let mut local = shared(&[(key(A, 1), note("old", 1))], &[]);
        let remote = shared(&[(key(A, 1), note("new", 2))], &[]);
        let changes = local.merge(&remote);
        assert_eq!(local.notes[&key(A, 1)].text, "new");
        assert_eq!(changes.changed, vec![key(A, 1)]);

        let lower = shared(&[(key(A, 1), note("older", 1))], &[]);
        assert!(local.merge(&lower).is_empty());
        assert_eq!(local.notes[&key(A, 1)].text, "new");
    }

    #[test]
    fn an_equal_revision_tie_ends_the_same_both_ways() {
        let one = shared(&[(key(A, 1), note("apple", 3))], &[]);
        let two = shared(&[(key(A, 1), note("banana", 3))], &[]);
        let mut ab = one.clone();
        ab.merge(&two);
        let mut ba = two.clone();
        ba.merge(&one);
        assert_eq!(ab, ba);
        assert_eq!(ab.notes[&key(A, 1)].text, "banana");
    }

    #[test]
    fn a_removed_key_never_comes_back() {
        let mut local = Shared::default();
        local.remove(&key(A, 1));
        let stale = shared(&[(key(A, 1), note("the key is in the pot", 1))], &[]);
        let changes = local.merge(&stale);
        assert!(changes.is_empty());
        assert!(local.notes.is_empty());
        assert!(local.removed.contains(&key(A, 1)));
    }

    #[test]
    fn dedup_keeps_the_smallest_key_and_merges_agree() {
        let first = shared(&[(key(A, 1), note("The key  is in the pot", 1))], &[]);
        let second = shared(&[(key(B, 1), note("the key is in the pot", 1))], &[]);
        let mut ab = first.clone();
        let changes_ab = ab.merge(&second);
        let mut ba = second.clone();
        let changes_ba = ba.merge(&first);
        assert_eq!(ab, ba);
        assert_eq!(ab.digest(), ba.digest());
        assert_eq!(ab.notes.keys().collect::<Vec<_>>(), vec![&key(A, 1)]);
        assert!(ab.removed.contains(&key(B, 1)));
        assert_eq!(changes_ab.removed, vec![key(B, 1)]);
        assert_eq!(changes_ba.removed, vec![key(B, 1)]);
    }

    #[test]
    fn drop_foreign_keeps_own_notes_and_all_removals() {
        let mut local = shared(
            &[(key(A, 1), note("own", 1)), (key(B, 1), note("theirs", 1))],
            &[key(B, 2)],
        );
        let dropped = local.drop_foreign(A);
        assert_eq!(dropped, vec![key(B, 1)]);
        assert_eq!(local.notes.keys().collect::<Vec<_>>(), vec![&key(A, 1)]);
        assert_eq!(local.removed, BTreeSet::from([key(B, 2)]));
        assert!(local.drop_foreign(A).is_empty());
    }

    #[test]
    fn the_digest_is_equal_only_for_the_same_keys_revisions_and_removals() {
        let base = shared(&[(key(A, 1), note("text", 1))], &[key(B, 2)]);
        let same_text_other = shared(&[(key(A, 1), note("other text", 1))], &[key(B, 2)]);
        assert_eq!(base.digest(), same_text_other.digest());

        let higher = shared(&[(key(A, 1), note("text", 2))], &[key(B, 2)]);
        assert_ne!(base.digest(), higher.digest());

        let no_removal = shared(&[(key(A, 1), note("text", 1))], &[]);
        assert_ne!(base.digest(), no_removal.digest());

        let other_id = shared(&[(key(A, 2), note("text", 1))], &[key(B, 2)]);
        assert_ne!(base.digest(), other_id.digest());
    }

    #[test]
    fn from_wire_drops_each_kind_of_invalid_entry() {
        let valid = |origin: &str, id: u64, text: &str| PeerNote {
            origin: origin.into(),
            id,
            revision: 1,
            text: text.into(),
            ..Default::default()
        };
        let wire = PeerNotes {
            notes: vec![
                valid("02-00-00-AA-AA-AA", 3, "kept"),
                valid("not a mac", 4, "bad origin"),
                valid(A, 0, "zero id"),
                valid(A, 5, ""),
                valid(A, 6, &"x".repeat(MAX_TEXT + 1)),
                valid(A, 7, &"x".repeat(MAX_TEXT)),
            ],
            removed: vec![PeerNoteRemovals {
                origin: "bad".into(),
                ids: vec![1],
                ..Default::default()
            }],
            ..Default::default()
        };
        let parsed = Shared::from_wire(&wire);
        assert_eq!(
            parsed.notes.keys().collect::<Vec<_>>(),
            vec![&key(A, 3), &key(A, 7)]
        );
        assert_eq!(parsed.notes[&key(A, 3)].text, "kept");
        assert!(parsed.removed.is_empty());
    }

    #[test]
    fn to_wire_and_from_wire_carry_the_same_notes() {
        let mut dashboard = note("from the dashboard", 2);
        dashboard.source = Source::Dashboard;
        let local = shared(
            &[(key(A, 3), note("from voice", 1)), (key(B, 1), dashboard)],
            &[key(A, 9), key(A, 1)],
        );
        let wire = local.to_wire(PeerSender::default());
        assert_eq!(wire.notes[0].origin, A);
        assert_eq!(wire.removed.len(), 1);
        assert_eq!(wire.removed[0].ids, vec![1, 9]);
        assert_eq!(Shared::from_wire(&wire), local);
    }

    #[test]
    fn only_carries_the_removals_among_the_keys() {
        let local = shared(
            &[
                (key(A, 1), note("kept", 1)),
                (key(B, 1), note("not sent", 1)),
            ],
            &[key(A, 2)],
        );
        let part = local.only(&[key(A, 1), key(A, 2)]);
        assert_eq!(part.notes.keys().collect::<Vec<_>>(), vec![&key(A, 1)]);
        assert_eq!(part.removed, BTreeSet::from([key(A, 2)]));
    }
}
