//! The notes the brain keeps when someone asks it to remember something
//! (ADR 0042): short texts in `notes.toml` beside `people.toml`, each in the
//! notes for everyone or in one person's. The tools save and forget them by
//! voice ([`crate::tools::notes`]); the People page changes them on the
//! dashboard. A note whose list names nobody on the list is never shown and
//! never put in a prompt.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Inner, People, Person, changed, invalid};
use crate::standalone::service::Refusal;

pub const MAX_NOTES: usize = 25;
pub const MAX_NOTE: usize = 200;
/// The list of the notes for everyone.
pub const EVERYONE: &str = "everyone";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Voice,
    Dashboard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Assigned by pinnad (`n1`, `n2`, ...) and never reused.
    pub id: String,
    /// [`EVERYONE`], or the id of the person the note is about.
    pub list: String,
    pub text: String,
    /// When the note was saved or last changed, in milliseconds since the Unix
    /// epoch.
    pub saved_unix_ms: u64,
    pub source: Source,
    /// Goes up with every change; an edit names the revision it was made on.
    pub revision: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesFile {
    /// The number the next note's id takes; it only grows, so an id isn't
    /// reused after its note was removed.
    next_id: u64,
    notes: Vec<Note>,
}

/// A note to add or change.
pub struct NoteEdit {
    /// `None` adds a note.
    pub id: Option<String>,
    /// The revision the edit started from. `None` changes the note as it is
    /// now, which is how a replacement by voice goes.
    pub revision: Option<u64>,
    pub list: String,
    pub text: String,
    pub source: Source,
}

/// The note's text as it is kept: trimmed, not empty, and at most
/// [`MAX_NOTE`] characters.
fn check_text(text: &str) -> Result<(), Refusal> {
    if text.is_empty() {
        return Err(invalid("A note needs text. Write what to remember."));
    }
    if text.chars().count() > MAX_NOTE {
        return Err(invalid("A note has at most 200 characters. Shorten it."));
    }
    Ok(())
}

/// Whether a note's list is `everyone` or a person on the list now.
fn live(people: &[Person], list: &str) -> bool {
    list == EVERYONE || people.iter().any(|p| p.id == list)
}

fn count_in(notes: &[Note], list: &str) -> usize {
    notes.iter().filter(|n| n.list == list).count()
}

/// The list's name as a sentence starts with it.
fn list_name(people: &[Person], list: &str) -> String {
    if list == EVERYONE {
        return "The notes for everyone".into();
    }
    people
        .iter()
        .find(|p| p.id == list)
        .map_or_else(|| "These notes".into(), |p| format!("{}'s notes", p.name))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl People {
    /// Every note whose list is on the list now, oldest first. Reads no file.
    pub fn notes(&self) -> Vec<Note> {
        let inner = self.inner();
        let mut notes: Vec<Note> = inner
            .notes
            .notes
            .iter()
            .filter(|n| live(&inner.value.people, &n.list))
            .cloned()
            .collect();
        notes.sort_by_key(|n| n.saved_unix_ms);
        notes
    }

    /// Add a note, or change its text or list. Returns the note as saved.
    pub fn set_note(&self, edit: NoteEdit) -> Result<Note, Refusal> {
        let text = edit.text.trim().to_owned();
        check_text(&text)?;
        let list = edit.list;
        let mut inner = self.inner();
        if !live(&inner.value.people, &list) {
            return Err(Refusal::NotFound(
                "There is no such list. Choose everyone or a person on the list.".into(),
            ));
        }
        let mut next = inner.notes.clone();
        let saved = match &edit.id {
            None => {
                if count_in(&next.notes, &list) >= MAX_NOTES {
                    return Err(invalid(format!(
                        "{} are full: {MAX_NOTES} notes. Remove one before you add another.",
                        list_name(&inner.value.people, &list)
                    )));
                }
                let id = format!("n{}", next.next_id.max(1));
                next.next_id = next.next_id.max(1) + 1;
                let note = Note {
                    id,
                    list,
                    text,
                    saved_unix_ms: now_ms(),
                    source: edit.source,
                    revision: 1,
                };
                next.notes.push(note.clone());
                note
            }
            Some(id) => {
                let Some(at) = next.notes.iter().position(|n| &n.id == id) else {
                    return Err(Refusal::Conflict(
                        "This note was removed meanwhile. Reload to see the change.".into(),
                    ));
                };
                let current = next.notes[at].clone();
                if let Some(revision) = edit.revision
                    && current.revision != revision
                {
                    return Err(changed("this note"));
                }
                if current.text == text && current.list == list {
                    return Ok(current);
                }
                if current.list != list && count_in(&next.notes, &list) >= MAX_NOTES {
                    return Err(invalid(format!(
                        "{} are full: {MAX_NOTES} notes. Remove one before you add another.",
                        list_name(&inner.value.people, &list)
                    )));
                }
                let note = &mut next.notes[at];
                note.list = list;
                note.text = text;
                note.saved_unix_ms = now_ms();
                note.source = edit.source;
                note.revision += 1;
                note.clone()
            }
        };
        Self::save_notes(&mut inner, next)?;
        Ok(saved)
    }

    /// Remove a note. An id that isn't there is already gone.
    pub fn delete_note(&self, id: &str) -> Result<(), Refusal> {
        let mut inner = self.inner();
        if !inner.notes.notes.iter().any(|n| n.id == id) {
            return Ok(());
        }
        let mut next = inner.notes.clone();
        next.notes.retain(|n| n.id != id);
        Self::save_notes(&mut inner, next)
    }

    /// Remove the notes of a person who was removed from the list. A failed
    /// save is logged; the notes stay out of sight either way, because their
    /// list is no longer on the list.
    pub(super) fn forget_notes_of(inner: &mut Inner, person: &str) {
        let mut next = inner.notes.clone();
        next.notes.retain(|n| n.list != person);
        inner.notes_store.save(&next);
        inner.notes = next;
    }

    fn save_notes(inner: &mut Inner, next: NotesFile) -> Result<(), Refusal> {
        inner.notes_store.try_save(&next).map_err(|e| {
            Refusal::Precondition(format!(
                "Pinna couldn't save the notes: {e}. Check the satellite's storage and try again."
            ))
        })?;
        inner.notes = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::people::{Paths, PersonEdit};

    struct Rig {
        dir: tempfile::TempDir,
        people: Arc<People>,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let people = Self::open(dir.path());
            Self { dir, people }
        }

        /// The files are beside `settings.toml`, which a test needn't write.
        fn open(dir: &Path) -> Arc<People> {
            People::open(
                &Paths::beside(&dir.join("settings.toml")),
                "/nonexistent/speaker.onnx".into(),
            )
        }

        fn person(&self, name: &str) -> String {
            self.people
                .set_person(PersonEdit {
                    id: None,
                    revision: 0,
                    name: name.into(),
                    instructions: String::new(),
                })
                .unwrap()
                .id
        }

        fn add(&self, list: &str, text: &str) -> Result<Note, Refusal> {
            self.people.set_note(NoteEdit {
                id: None,
                revision: None,
                list: list.into(),
                text: text.into(),
                source: Source::Voice,
            })
        }

        fn edit(
            &self,
            id: &str,
            revision: Option<u64>,
            list: &str,
            text: &str,
        ) -> Result<Note, Refusal> {
            self.people.set_note(NoteEdit {
                id: Some(id.into()),
                revision,
                list: list.into(),
                text: text.into(),
                source: Source::Dashboard,
            })
        }
    }

    fn sentence(r: Result<impl std::fmt::Debug, Refusal>) -> String {
        r.unwrap_err().sentence().to_owned()
    }

    #[test]
    fn a_note_is_kept_with_its_list_source_and_revision() {
        let rig = Rig::new();
        let note = rig
            .add(EVERYONE, "  The spare key is in the blue pot. ")
            .unwrap();
        assert_eq!(
            (note.id.as_str(), note.list.as_str(), note.revision),
            ("n1", EVERYONE, 1)
        );
        assert_eq!(note.text, "The spare key is in the blue pot.");
        assert_eq!(note.source, Source::Voice);
        assert!(note.saved_unix_ms > 0);
        let mode = std::fs::metadata(rig.dir.path().join("notes.toml")).unwrap();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
            0o600
        );
        let text = std::fs::read_to_string(rig.dir.path().join("notes.toml")).unwrap();
        assert!(text.contains("[[notes]]"), "{text}");
        assert!(text.contains("source = \"voice\""), "{text}");
    }

    #[test]
    fn text_is_at_least_one_and_at_most_two_hundred_characters() {
        let rig = Rig::new();
        assert_eq!(
            sentence(rig.add(EVERYONE, "  \n ")),
            "A note needs text. Write what to remember."
        );
        assert!(rig.add(EVERYONE, &"é".repeat(MAX_NOTE)).is_ok());
        assert_eq!(
            sentence(rig.add(EVERYONE, &"é".repeat(MAX_NOTE + 1))),
            "A note has at most 200 characters. Shorten it."
        );
    }

    #[test]
    fn a_list_holds_twenty_five_notes_and_names_itself_when_full() {
        let rig = Rig::new();
        let anna = rig.person("Anna");
        for n in 0..MAX_NOTES {
            rig.add(&anna, &format!("fact {n}")).unwrap();
        }
        assert_eq!(
            sentence(rig.add(&anna, "one more")),
            "Anna's notes are full: 25 notes. Remove one before you add another."
        );
        for n in 0..MAX_NOTES {
            rig.add(EVERYONE, &format!("home {n}")).unwrap();
        }
        assert_eq!(
            sentence(rig.add(EVERYONE, "one more")),
            "The notes for everyone are full: 25 notes. Remove one before you add another."
        );
    }

    #[test]
    fn moving_a_note_into_a_full_list_is_refused() {
        let rig = Rig::new();
        let anna = rig.person("Anna");
        for n in 0..MAX_NOTES {
            rig.add(&anna, &format!("fact {n}")).unwrap();
        }
        let loose = rig.add(EVERYONE, "the bins").unwrap();
        assert!(sentence(rig.edit(&loose.id, Some(1), &anna, "the bins")).contains("are full"));
    }

    #[test]
    fn ids_are_not_reused_after_a_removal_or_a_restart() {
        let rig = Rig::new();
        rig.add(EVERYONE, "one").unwrap();
        rig.add(EVERYONE, "two").unwrap();
        rig.people.delete_note("n2").unwrap();
        let again = Rig::open(rig.dir.path());
        let three = again.set_note(NoteEdit {
            id: None,
            revision: None,
            list: EVERYONE.into(),
            text: "three".into(),
            source: Source::Voice,
        });
        assert_eq!(three.unwrap().id, "n3");
    }

    #[test]
    fn an_edit_names_the_revision_it_was_made_on() {
        let rig = Rig::new();
        rig.add(EVERYONE, "The key is in the blue pot.").unwrap();
        let edited = rig
            .edit("n1", Some(1), EVERYONE, "The key is in the green pot.")
            .unwrap();
        assert_eq!((edited.revision, edited.source), (2, Source::Dashboard));
        assert_eq!(
            sentence(rig.edit("n1", Some(1), EVERYONE, "Again.")),
            "Someone changed this note since you opened it. Reload to see the change."
        );
        let by_voice = rig.people.set_note(NoteEdit {
            id: Some("n1".into()),
            revision: None,
            list: EVERYONE.into(),
            text: "The blue pot.".into(),
            source: Source::Voice,
        });
        assert_eq!(by_voice.unwrap().revision, 3);
    }

    #[test]
    fn an_unchanged_edit_returns_the_note_as_it_is() {
        let rig = Rig::new();
        rig.add(EVERYONE, "The key is in the blue pot.").unwrap();
        let same = rig
            .edit("n1", Some(1), EVERYONE, "The key is in the blue pot.")
            .unwrap();
        assert_eq!((same.revision, same.source), (1, Source::Voice));
    }

    #[test]
    fn a_note_removed_meanwhile_is_refused_and_removing_an_absent_one_succeeds() {
        let rig = Rig::new();
        assert_eq!(
            sentence(rig.edit("n9", Some(1), EVERYONE, "Gone.")),
            "This note was removed meanwhile. Reload to see the change."
        );
        assert!(rig.people.delete_note("n9").is_ok());
    }

    #[test]
    fn a_list_must_be_everyone_or_a_person_on_the_list() {
        let rig = Rig::new();
        let refused = rig.add("p9", "Nobody's.").unwrap_err();
        assert!(matches!(refused, Refusal::NotFound(_)), "{refused:?}");
    }

    #[test]
    fn removing_a_person_removes_their_notes() {
        let rig = Rig::new();
        let anna = rig.person("Anna");
        rig.add(&anna, "my key is in the blue pot").unwrap();
        rig.add(EVERYONE, "the bins go out on Tuesday").unwrap();
        rig.people.delete_person(&anna).unwrap();
        let left = rig.people.notes();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].list, EVERYONE);
        let text = std::fs::read_to_string(rig.dir.path().join("notes.toml")).unwrap();
        assert!(!text.contains("blue pot"), "{text}");
    }

    #[test]
    fn a_note_whose_list_names_nobody_is_never_shown() {
        let rig = Rig::new();
        std::fs::write(
            rig.dir.path().join("notes.toml"),
            "next_id = 2\n\n[[notes]]\nid = \"n1\"\nlist = \"p7\"\ntext = \"my key\"\n\
             saved_unix_ms = 1\nsource = \"voice\"\nrevision = 1\n",
        )
        .unwrap();
        let again = Rig::open(rig.dir.path());
        let shown = again.notes();
        assert!(shown.is_empty(), "{shown:?}");
    }

    #[test]
    fn the_notes_survive_a_restart() {
        let rig = Rig::new();
        rig.add(EVERYONE, "the bins").unwrap();
        let again = Rig::open(rig.dir.path());
        assert_eq!(again.notes()[0].text, "the bins");
    }
}
