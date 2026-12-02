# ADR 0043: The notes for everyone are shared across the satellite group

Status: proposed (2026-12-02). Amends ADR 0042 (notes belong to one
satellite; notes stay on the satellite) and ADR 0026 (a fourth switch, two
calls in `PeerService`).

## Context

- **What the owner asked.** Should satellites run a distributed store for
  settings, the notes (ADR 0042) and similar state?
- **ADR 0042 keeps notes on one satellite.** "Remember that the spare key is
  in the blue pot" in the kitchen isn't known in the bedroom. It names two
  obstacles to sharing: a person's id differs between satellites, and two
  members could change one note at once.
- **The group already shares one thing.** The member list (ADR 0026) is
  merged entry by entry: each entry has a version, a change is pushed with
  `PutGroup` to every member that can be reached, and once a minute each
  member asks the others for their list with `GetGroup` and merges it. Calls
  are signed with the group's key and go over mutual TLS (ADR 0041).
- **A store that needs agreement doesn't fit.** Raft and its relatives write
  only when most members answer. With two satellites, one switched off stops
  every change, and each satellite has to work alone. The satellites' clocks
  may not be synced (ADR 0026), so time can't decide between two changes.
- **The data is small.** At most 25 notes for everyone, each at most 200
  characters (ADR 0042).
- **What belongs to one satellite stays there.** Volume, wake word,
  sensitivity, the name and the ring are set per satellite. Voiceprints
  depend on each model's microphones (ADR 0038).
- **A product review** (2026-12-02) of the first draft found: a change from
  any member that silently replaces another's loses a note nobody hears
  about; a fixed number of kept removals can bring a removed note back; a
  satellite that leaves kept the group's notes; a merge could push the
  prompt past ADR 0042's budget; the same fact saved in two rooms became two
  notes; and sharing had no switch. This version answers each.

## Decision

### What is shared

- **The notes for everyone.** A person's notes stay on their satellite until
  people themselves are shared, which needs one person id across the group
  (planned, not decided).
- **No general store.** Other state that should reach every member gets its
  own entry kind on the same merge, decided in its own record. Settings such
  as the brain and its keys are better copied once, to a new member, than
  kept in step (planned, not decided).

### A note's identity and who changes it

- **A note shared in the group is known by the satellite that saved it and
  a number that satellite drew for it at random**, below 2^48, such as
  `aa:bb:cc:dd:ee:ff/91c5a3e07d12`. Not the note's short id: a factory reset
  starts those again at `n1` while the other members still hold the old
  ones. Each satellite keeps its own short ids (`n1`, `n2`, ...) for the
  prompt and the dashboard, and gives a note it receives an id of its own.
  A note saved before this change belongs to the satellite it's on, and
  gets its number when pinnad starts.
- **Only the satellite that saved a note changes its text.** On another
  member, replacing a note (by voice or on the dashboard) removes it from
  the group and keeps the new text there as that member's note, under a new
  number and the same short id.
- **Any member removes a note.** A removal is final: a satellite never
  draws a number it holds or removed. After a factory reset, which forgets
  both, a 48-bit random number matches an old one only by chance.
- **Moving a note** from the notes for everyone to a person's notes removes
  it from the group; moving one to the notes for everyone shares it as a new
  note.

### The merge

- **Per note: a removal wins; otherwise the higher revision wins.** Only the
  satellite that saved a note raises its revision, so two members never hold
  two different texts at one revision. If a faulty member sends one anyway,
  the greater text wins, so that the members still agree.
- **Removals are kept for as long as the notes are**, as the satellite and
  the numbers of the removed notes. Leaving, rejoining or a member that was
  off for months never brings a removed note back. A removal takes seven
  bytes: beside a full list, `PeerService`'s 64 KiB body holds about 7,000,
  nearly ten years at two removals a day.
- **The same fact saved in two rooms is kept once.** When two notes for
  everyone have the same text, ignoring case and spacing, every member keeps
  the one whose identity sorts first and removes the others. Each member
  applies the same rule when a merge brings the notes together, so they
  agree. Until then, the member that saved the second note holds both.
- **A list may pass 25 after a merge**, when two members filled it while
  apart. The prompt carries the 25 newest; `save_note` refuses while the list
  is full, as it does today; the dashboard says how many notes are over the
  limit and asks to remove some.
- **A received note is checked:** it must be for everyone and hold 1 to 200
  characters. Others are dropped, and a message's notes past the first
  1,000 aren't read. The rule that a note uses only the person's
  words (ADR 0042) ran where the note was said; the group's key is the
  boundary, as for `Call` and `Deliver`.
- **`notes.toml` is written only when a merge changes something.**

### Calls between members

- **Two calls in `PeerService`**, signed and over mutual TLS like the others:
  - `GetNotes`: after the minute's exchange of the member list, a member asks
    each member it reached for its notes for everyone, sending a digest of its
    own. The answer is empty when the digests match.
  - `PutNotes`: a change by voice or on the dashboard goes at once to every
    member that can be reached, with the notes and removals that changed.
- **Only members that say they share are called.** Each signed call and
  answer carries the sender's switch. A member on an older Pinna says
  nothing, which reads as off, so it is never called. A member that has no
  notes store answers `unimplemented`; that is logged once.
- **A member in Home Assistant mode** keeps and passes on notes, though it
  doesn't use them.

### Joining and leaving

- **Joining, or turning the switch on in a group, merges** the satellite's
  notes for everyone with those of the members that share, at the next
  exchange of the member list, duplicates kept once.
- **Leaving the group, being removed from it, or turning sharing off** drops
  the notes this satellite received from others. It keeps those saved on it.
  The others keep them too: notes saved on a satellite that left stay with
  the group until someone removes them. The Satellite group page says so.
- **A group that ends because the others left or were removed** leaves its
  last member with every note. Replacing one satellite of a pair loses no
  notes: the new one gets them once it joins with the switch on.
- **A factory reset** removes this satellite's copy, as ADR 0042 says. The
  others keep the notes it shared.

### The switch

- ***Share notes in the group*, off by default**, on the Satellite group
  page, next to *Control from the group* and *Answer once in the group*. A
  note for everyone can be said by anyone at a satellite, a guest included;
  the owner decides, member by member, that those notes reach the other
  rooms. The receiver chooses: while it's off, a member neither sends nor
  takes notes, and refuses `GetNotes` and `PutNotes` with
  `failed_precondition`. It's a field of `[group]` in `standalone.toml` and
  of `SetSatelliteGroupRequest`. Not a Home Assistant entity: it's how the
  satellite is set up, not how it behaves at a given time (ADR 0026).
- **The Satellite group page says which members share**: "Shares notes" on
  each member whose last signed call or answer said its switch is on, and,
  while this satellite shares, "Doesn't share notes" on the others it heard
  from. A group where only some members share looks complete otherwise.
- **The People page says where the notes for everyone go**: "Shared with the
  satellite group" while the switch is on in a group, and on each note the
  satellite it was saved on. A satellite that is no longer a member is
  named by its MAC. Changing a note another satellite saved, the form says
  first that saving replaces it on every satellite with a note saved here.
- **`save_note`'s result says it**: "Saved to the notes for everyone, shared
  with the satellite group (n4): ...", so the brain can tell the person.

### Logs

- One line when a merge changes the notes, with the member and the counts,
  such as "satellite group: notes for everyone from Kitchen: 2 new, 0
  changed, 1 removed". Never a note's text.

## Consequences

- A household's notes for everyone are the same in every room, within a
  minute, or as soon as a member that was off comes back.
- A replaced note keeps the person who said the replacement in the read-back
  loop: the new note is theirs, on their satellite.
- Two contradicting notes ("the key is in the blue pot", "the key is in the
  green pot") can both be kept when they were saved in two rooms. The brain
  sees each note's date.
- With sharing on, a guest's note for everyone reaches every room that has
  it on. The owner turned it on and sees every note on the dashboard; a
  removal on any member reaches the others.
- A household that wants the same notes in every room turns the switch on
  on each member.
- New: `GetNotes` and `PutNotes` with their messages in `peer.proto`; the
  switch and `SatelliteGroupMember.shares_notes` in `assistant.proto`;
  `Note.satellite`, `Note.saved_elsewhere` and
  `GetNotesResponse.shared_in_group` in `people.proto`; a pure merge in
  `pinnad`'s group module; a satellite, a number and removals in
  `notes.toml`; the People and Satellite group pages; the website's people
  and satellite group pages.
- **Tests:** unit tests for the merge (revisions, removals, duplicates,
  moves between lists, the limits, the digest, what leaving drops); the
  group's in-process tests for the minute's pull, the push, the switch, a
  member without a notes store, and what the last member keeps; `just
  check`, `just web-check`.

## Alternatives not taken

- **A replicated store with agreement (Raft, etcd).** It stops writing when
  most members are off, and with two satellites that is one.
- **A CRDT library.** Every dependency ships to the device; notes need one
  rule per note.
- **Any member changes a note's text, and the higher revision wins.** Two
  rooms changing one note in the same minute lose one change, and nobody
  hears it.
- **Keeping the last 500 removals.** A member that was off for longer brings
  removed notes back.
- **Keeping removals until every member has seen them.** It needs a record
  of what each member acknowledged. Kept removals are small.
- **A satellite that leaves keeps every note.** It might leave the
  household; notes saved elsewhere are the group's.
- **The switch on by default.** Joining a group, for answering once or
  calling between rooms, would also start sending what anyone said at one
  satellite to every other, without the owner having asked for that.
- **Showing the duplicates before a join.** Duplicates are kept once without
  asking; the dashboard shows the result.
- **Naming in `save_note`'s result the members that got the note.** The
  push runs after the reply is chosen; a member that is off gets it later.
- **Sharing a person's notes now.** A person's id differs between
  satellites.
