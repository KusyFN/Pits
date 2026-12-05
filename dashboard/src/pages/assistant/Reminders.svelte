<!-- Reminders and alarms (ADR 0047): the ones the satellite rings in standalone
     mode, and the missed ones. An edit names the revision it started from; one
     made on an older version is refused, and the form keeps the owner's text. -->
<script lang="ts">
  import { onMount, tick } from "svelte";

  import type { Reminder } from "../../gen/pinna/v1/assistant_pb.ts";
  import Confirm from "../../lib/Confirm.svelte";
  import { device } from "../../lib/device.svelte.ts";
  import Dropdown from "../../lib/Dropdown.svelte";
  import Group from "../../lib/Group.svelte";
  import Icon from "../../lib/Icon.svelte";
  import InstructionsField from "../../lib/InstructionsField.svelte";
  import { CHANGED_ELSEWHERE, people } from "../../lib/people.svelte.ts";
  import {
    DAYS,
    problem,
    type RepeatKind,
    type ReminderFields,
    reminderRequest,
    stateWords,
    whenWords,
    whoseWords,
  } from "../../lib/reminders.ts";
  import { reminders } from "../../lib/reminders.svelte.ts";
  import { toasts } from "../../lib/toast.svelte.ts";

  const DAY_LABELS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
  const REPEATS: { id: RepeatKind; label: string }[] = [
    { id: "once", label: "Once" },
    { id: "daily", label: "Every day" },
    { id: "weekdays", label: "Weekdays" },
    { id: "weekends", label: "Weekends" },
    { id: "days", label: "Chosen days" },
  ];

  const live = $derived(device.link === "live");
  const zone = $derived(device.status?.settings?.timeZone || "UTC");
  const list = $derived(reminders.view?.reminders ?? []);
  const standalone = $derived(reminders.view?.standalone ?? true);
  const timeZoneSet = $derived(reminders.view?.timeZoneSet ?? true);
  const maxReminders = $derived(reminders.view?.maxReminders ?? 0);
  const maxCharacters = $derived(reminders.view?.maxCharacters ?? 0);
  const persons = $derived((people.view?.people ?? []).map((p) => ({ id: p.id, name: p.name })));
  const whose = $derived([{ id: "everyone", label: "Everyone" }, ...persons.map((p) => ({ id: p.id, label: p.name }))]);
  const full = $derived(list.length >= maxReminders && maxReminders > 0);

  onMount(() => {
    void reminders.load();
    if (!people.view) void people.load();
  });

  // "new", a reminder's id, or nothing.
  let editing = $state<string | null>(null);
  let form = $state<ReminderFields>(blank());
  let revision = 0n;
  // The sentence that refused a save or a removal, shown next to the reminder it is about.
  let error = $state<{ id: string; text: string } | null>(null);
  let removing = $state<Reminder | null>(null);
  let confirming = $state(false);

  // Today in the satellite's zone, so the default date is the satellite's.
  function blank(): ReminderFields {
    return {
      list: "everyone",
      date: new Date().toLocaleDateString("sv-SE", { timeZone: zone }),
      time: "07:00",
      kind: "once",
      days: DAYS.map(() => false),
      text: "",
    };
  }

  // The repeat the form shows for a stored one: "mon,wed" is the chosen days.
  function kindOf(repeat: string): RepeatKind {
    return repeat === "once" || repeat === "daily" || repeat === "weekdays" || repeat === "weekends" ? repeat : "days";
  }

  function startEdit(r: Reminder, why: string | null = null) {
    form = {
      list: r.list,
      date: r.at.slice(0, 10),
      time: r.at.slice(11, 16),
      kind: kindOf(r.repeat),
      days: DAYS.map((d) => r.repeat.split(",").includes(d)),
      text: r.text,
    };
    revision = r.revision;
    error = why ? { id: r.id, text: why } : null;
    editing = r.id;
    void tick().then(() => document.getElementById(`reminder-words-${r.id}`)?.focus());
  }

  function startAdd() {
    form = blank();
    error = null;
    editing = "new";
    void tick().then(() => document.getElementById("reminder-words-new")?.focus());
  }

  // Back to where the owner was: the reminder's Change button, or Add.
  async function closeForm(afterId: string | null) {
    editing = null;
    error = null;
    await tick();
    document.getElementById(afterId ? `change-reminder-${afterId}` : "add-reminder")?.focus();
  }

  async function save() {
    if (!editing) return;
    const id = editing === "new" ? "" : editing;
    const refused = await reminders.set(reminderRequest(form, id, revision));
    if (!refused) {
      toasts.show("Saved");
      await closeForm(id || null);
      return;
    }
    error = { id: editing, text: refused };
    if (refused === CHANGED_ELSEWHERE && id) {
      // The list was read again: show the reminder as it is now.
      const now = list.find((r) => r.id === id);
      if (now) startEdit(now, refused);
      else await closeForm(null);
    }
  }

  async function remove(r: Reminder) {
    const refused = await reminders.remove(r.id);
    if (refused) {
      error = { id: r.id, text: refused };
      return;
    }
    error = null;
    toasts.show("Removed");
    await tick();
    document.getElementById("add-reminder")?.focus();
  }

  // Escape closes only the reminder's form; Ctrl+Enter saves.
  function keys(e: KeyboardEvent, afterId: string | null) {
    if (e.key === "Escape") {
      e.stopPropagation();
      void closeForm(afterId);
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      (e.currentTarget as HTMLElement).closest("form")?.requestSubmit();
    }
  }

  const refusal = (id: string) => (error?.id === id ? error.text : null);
</script>

{#snippet fields(id: string, afterId: string | null)}
  <div class="form">
    <div class="pn-field">
      <span id="{id}-whose-label" class="pn-field-label">For</span>
      <Dropdown
        id="{id}-whose"
        value={form.list}
        options={whose}
        choose={(next) => (form.list = next)}
        disabled={!live || reminders.busy}
        labelledby="{id}-whose-label"
      />
    </div>
    <div class="when">
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-date">Date</label>
        <input id="{id}-date" class="pn-input" type="date" bind:value={form.date} disabled={!live} onkeydown={(e) => keys(e, afterId)} />
      </div>
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-time">Time</label>
        <input id="{id}-time" class="pn-input" type="time" bind:value={form.time} disabled={!live} onkeydown={(e) => keys(e, afterId)} />
      </div>
    </div>
    <div class="pn-field">
      <span id="{id}-repeat-label" class="pn-field-label">Repeat</span>
      <Dropdown
        id="{id}-repeat"
        value={form.kind}
        options={REPEATS}
        choose={(next) => (form.kind = next as RepeatKind)}
        disabled={!live || reminders.busy}
        labelledby="{id}-repeat-label"
      />
    </div>
    {#if form.kind === "days"}
      <fieldset class="days" disabled={!live}>
        <legend class="pn-field-label">Days</legend>
        {#each DAY_LABELS as label, i (label)}
          <label class="day"><input type="checkbox" bind:checked={form.days[i]} /> {label}</label>
        {/each}
      </fieldset>
    {/if}
    <InstructionsField
      id="reminder-words-{id}"
      onkeydown={(e) => keys(e, afterId)}
      label="Words"
      bind:value={form.text}
      max={maxCharacters}
      hint="What the satellite says when it comes due. Leave it empty for an alarm, which rings without words."
      error={refusal(id)}
      disabled={!live}
      oninput={() => (error = null)}
    />
  </div>
{/snippet}

<Group title="Reminders and alarms">
  {#snippet aside()}{#if list.length}{list.length}{/if}{/snippet}

  {#if !timeZoneSet}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">Set the time zone first</span>
        <span class="pn-row-hint is-caution">A reminder's time is read in the satellite's time zone. <a href="#/system">Set it under System</a>.</span>
      </div>
    </div>
  {/if}

  {#if reminders.view === null && reminders.error}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">The reminders couldn't be read</span>
        <span class="pn-row-hint is-danger">{reminders.error}</span>
      </div>
      <button class="pn-btn" type="button" onclick={() => reminders.load()}>Try again</button>
    </div>
  {:else if reminders.view}
    {#each list as r (r.id)}
      {@const missed = r.missedUnixMs > 0n}
      {#if editing === r.id}
        <div class="pn-row is-stack">
          <form
            class="form"
            onsubmit={(e) => {
              e.preventDefault();
              if (!problem(form, maxCharacters) && !reminders.busy && live) void save();
            }}
          >
            {@render fields(r.id, r.id)}
            <div class="actions">
              <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || reminders.busy || !!problem(form, maxCharacters)}>Save</button>
              <button class="pn-btn" type="button" disabled={reminders.busy} onclick={() => closeForm(r.id)}>Cancel</button>
            </div>
            {#if problem(form, maxCharacters)}<p class="pn-field-hint">{problem(form, maxCharacters)}</p>{/if}
          </form>
        </div>
      {:else}
        <div class="pn-row">
          <div class="pn-row-text">
            <span class="pn-row-label words">{r.text || "Alarm"}</span>
            <span class="pn-row-hint">{whoseWords(r.list, persons)}, {whenWords(r.at, r.repeat)}</span>
            <span class="pn-row-hint" class:is-caution={missed}>{stateWords(missed, standalone)}</span>
            {#if error?.id === r.id}<span class="pn-field-error" role="alert"><Icon name="alert" />{error.text}</span>{/if}
          </div>
          <button
            id="change-reminder-{r.id}"
            class="pn-btn pn-btn-sm"
            type="button"
            disabled={!live || reminders.busy || editing !== null}
            aria-label="Change reminder"
            onclick={() => startEdit(r)}
          >
            Change
          </button>
          <button
            class="pn-btn pn-btn-sm pn-btn-quiet remove"
            type="button"
            disabled={!live || reminders.busy || editing !== null}
            aria-label="Remove reminder"
            onclick={() => {
              removing = r;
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
            <span class="pn-row-label">No reminders</span>
            <span class="pn-row-hint">Say "Remind me at six to call the plumber" to the satellite, or add one here.</span>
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
            if (!problem(form, maxCharacters) && !reminders.busy && live) void save();
          }}
        >
          {@render fields("new", null)}
          <div class="actions">
            <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || reminders.busy || !!problem(form, maxCharacters)}>Add</button>
            <button class="pn-btn" type="button" disabled={reminders.busy} onclick={() => closeForm(null)}>Cancel</button>
          </div>
          {#if problem(form, maxCharacters)}<p class="pn-field-hint">{problem(form, maxCharacters)}</p>{/if}
        </form>
      </div>
    {:else}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label">Add a reminder</span>
          <span class="pn-row-hint" class:is-caution={full || !timeZoneSet || !standalone}>
            {#if full}
              The satellite holds {maxReminders} reminders and alarms. Remove one to add another.
            {:else if !timeZoneSet}
              Set the satellite's time zone under System first.
            {:else if !standalone}
              {list.length} of {maxReminders}. They ring once the satellite is in standalone mode.
            {:else}
              {list.length} of {maxReminders}
            {/if}
          </span>
        </div>
        <button id="add-reminder" class="pn-btn" type="button" disabled={!live || full || !timeZoneSet || reminders.busy} onclick={startAdd}>Add</button>
      </div>
    {/if}
  {/if}

  {#snippet foot()}
    Reminders ring for the room, whoever's they are. A missed reminder waits for someone to talk to the satellite or
    press Action, for up to a day. A missed alarm isn't said later. Reminders ring only in standalone mode, and the
    satellite's time zone must be set.
  {/snippet}
</Group>

<Confirm
  bind:open={confirming}
  title="Remove this reminder?"
  action="Remove"
  danger
  confirm={() => {
    if (removing) void remove(removing);
  }}
>
  <p>{removing ? `${removing.text || "Alarm"}, ${whenWords(removing.at, removing.repeat)}` : ""}</p>
  <p>The satellite forgets it. A reminder that is ringing now stops.</p>
</Confirm>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .when {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(10em, 1fr));
    gap: var(--space-3);
  }
  .days {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    margin: 0;
    padding: 0;
    border: 0;
  }
  .day {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .words {
    white-space: pre-wrap;
  }
  .remove {
    color: var(--danger);
  }
</style>
