<!-- The notes one list keeps (ADR 0042): the notes for everyone, or one person's.
     An edit names the revision it started from; one made on an older version is
     refused, and the note shows the current text. -->
<script lang="ts">
  import { tick } from "svelte";

  import type { Note } from "../../gen/pinna/v1/people_pb.ts";
  import { chars } from "../../lib/assistant.ts";
  import Confirm from "../../lib/Confirm.svelte";
  import { device } from "../../lib/device.svelte.ts";
  import Icon from "../../lib/Icon.svelte";
  import InstructionsField from "../../lib/InstructionsField.svelte";
  import { noteDate, noteFullReason, noteReplaceWarning, noteSourceLine } from "../../lib/people.ts";
  import { CHANGED_ELSEWHERE, people } from "../../lib/people.svelte.ts";
  import { toasts } from "../../lib/toast.svelte.ts";

  let {
    list,
    label,
  }: {
    /** "everyone", or the person's id. */
    list: string;
    /** The list's name for a sentence: "The notes for everyone", "Anna's notes". */
    label: string;
  } = $props();

  const live = $derived(device.link === "live");
  const maxNotes = $derived(people.view?.limits?.maxNotes ?? 0);
  const maxNote = $derived(people.view?.limits?.maxNote ?? 0);
  const mine = $derived((people.notes ?? []).filter((n) => n.list === list));
  const full = $derived(noteFullReason(mine.length, maxNotes, label, people.sharedInGroup && list === "everyone"));

  // "new", a note's id, or nothing. A note removed meanwhile closes its form.
  let editing = $state<string | null>(null);
  let text = $state("");
  let revision = 0n;
  const tooLong = $derived(maxNote > 0 && chars(text) > maxNote);
  // The sentence that refused an edit or a removal, shown next to the note it is about.
  let error = $state<{ id: string; text: string } | null>(null);
  // The note the owner asked to remove, waiting for the dialog's answer.
  let removing = $state<Note | null>(null);
  let confirming = $state(false);

  $effect(() => {
    if (people.notes && editing && editing !== "new" && !mine.some((n) => n.id === editing)) editing = null;
  });

  function startEdit(note: Note) {
    text = note.text;
    revision = note.revision;
    error = null;
    editing = note.id;
    void tick().then(() => document.getElementById(`note-text-${note.id}`)?.focus());
  }

  function startAdd() {
    text = "";
    error = null;
    editing = "new";
    void tick().then(() => document.getElementById("note-text-new")?.focus());
  }

  // Back to where the owner was: the note's Change button, or Add after a new note or a cancel.
  async function closeForm(afterId: string | null) {
    editing = null;
    error = null;
    await tick();
    document.getElementById(afterId ? `change-note-${afterId}` : `add-note-${list}`)?.focus();
  }

  async function save() {
    if (!editing) return;
    const id = editing === "new" ? "" : editing;
    const refused = await people.setNote(id, revision, list, text.trim());
    if (!refused) {
      toasts.show("Saved");
      await closeForm(id || null);
      return;
    }
    error = { id: editing, text: refused };
    if (refused === CHANGED_ELSEWHERE && id) {
      // The list was read again: show the note as it is now.
      const now = mine.find((n) => n.id === id);
      if (now) {
        text = now.text;
        revision = now.revision;
      } else {
        await closeForm(null);
      }
    }
  }

  async function remove(note: Note) {
    const at = mine.findIndex((n) => n.id === note.id);
    const next = mine[at + 1]?.id ?? mine[at - 1]?.id ?? null;
    const refused = await people.deleteNote(note.id);
    if (refused) {
      error = { id: note.id, text: refused };
      return;
    }
    error = null;
    toasts.show("Removed");
    await tick();
    document.getElementById(next ? `change-note-${next}` : `add-note-${list}`)?.focus();
  }

  // Escape closes only the note's form, not the person's around it; Ctrl+Enter saves.
  function keys(e: KeyboardEvent, afterId: string | null) {
    if (e.key === "Escape") {
      e.stopPropagation();
      void closeForm(afterId);
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      (e.currentTarget as HTMLTextAreaElement).form?.requestSubmit();
    }
  }
</script>

{#if people.notes === null}
  {#if people.notesError}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">The notes couldn't be read</span>
        <span class="pn-row-hint is-danger">{people.notesError}</span>
      </div>
      <button class="pn-btn" type="button" onclick={() => people.load()}>Try again</button>
    </div>
  {/if}
{:else}
  {#each mine as note (note.id)}
    {#if editing === note.id}
      {@const replaces = noteReplaceWarning(note)}
      <div class="pn-row is-stack">
        <form
          class="form"
          onsubmit={(e) => {
            e.preventDefault();
            if (text.trim() && !tooLong && !people.busy && live) void save();
          }}
        >
          <InstructionsField
            id="note-text-{note.id}"
            onkeydown={(e) => keys(e, note.id)}
            label="Note"
            bind:value={text}
            max={maxNote}
            hint="Read with every request. Don't keep secrets in a note."
            error={error?.id === note.id ? error.text : null}
            disabled={!live}
            oninput={() => (error = null)}
          />
          {#if replaces}<p class="pn-row-hint is-caution">{replaces}</p>{/if}
          <div class="actions">
            <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || people.busy || !text.trim() || tooLong}>Save</button>
            <button class="pn-btn" type="button" disabled={people.busy} onclick={() => closeForm(note.id)}>Cancel</button>
          </div>
        </form>
      </div>
    {:else}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label note-text">{note.text}</span>
          <span class="pn-row-hint">{noteDate(note.savedUnixMs)}, {noteSourceLine(note.source)}{note.satellite ? `. Saved on ${note.satellite}` : ""}</span>
          {#if error?.id === note.id}<span class="pn-field-error" role="alert"><Icon name="alert" />{error.text}</span>{/if}
        </div>
        <button
          id="change-note-{note.id}"
          class="pn-btn pn-btn-sm"
          type="button"
          disabled={!live || people.busy || editing !== null}
          aria-label="Change note"
          onclick={() => startEdit(note)}
        >
          Change
        </button>
        <button
          class="pn-btn pn-btn-sm pn-btn-quiet remove"
          type="button"
          disabled={!live || people.busy || editing !== null}
          aria-label="Remove note"
          onclick={() => {
            removing = note;
            confirming = true;
          }}
        >
          Remove…
        </button>
      </div>
    {/if}
  {:else}
    {#if editing !== "new"}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label">Nothing yet</span>
          <span class="pn-row-hint">Say "Remember that ..." to the satellite, or add a note here.</span>
        </div>
      </div>
    {/if}
  {/each}
  {#if editing === "new"}
    <div class="pn-row is-stack">
      <form
        class="form"
        onsubmit={(e) => {
          e.preventDefault();
          if (text.trim() && !tooLong && !people.busy && live) void save();
        }}
      >
        <InstructionsField
          id="note-text-new"
          onkeydown={(e) => keys(e, null)}
          label="Note"
          bind:value={text}
          max={maxNote}
          hint="Read with every request. Don't keep secrets in a note."
          error={error?.id === "new" ? error.text : null}
          disabled={!live}
          oninput={() => (error = null)}
        />
        <div class="actions">
          <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || people.busy || !text.trim() || tooLong}>Add</button>
          <button class="pn-btn" type="button" disabled={people.busy} onclick={() => closeForm(null)}>Cancel</button>
        </div>
      </form>
    </div>
  {:else}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">Add a note</span>
        <span class="pn-row-hint" class:is-caution={!!full}>{full ?? `${mine.length} of ${maxNotes}`}</span>
      </div>
      <button
        id="add-note-{list}"
        class="pn-btn"
        type="button"
        disabled={!live || !!full || people.busy}
        onclick={startAdd}>Add</button
      >
    </div>
  {/if}
{/if}

<Confirm
  bind:open={confirming}
  title="Remove this note?"
  action="Remove"
  danger
  confirm={() => {
    if (removing) void remove(removing);
  }}
>
  <p>{removing?.text}</p>
  {#if people.sharedInGroup && list === "everyone"}
    <p>Every satellite in the group forgets it. To keep it again, add it here or say it again.</p>
  {:else}
    <p>The satellite forgets it. To keep it again, add it here or say it again.</p>
  {/if}
</Confirm>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .note-text {
    white-space: pre-wrap;
  }
  .remove {
    color: var(--danger);
  }
</style>
