<!-- Add one of the owner's calendar accounts, or change one: a CalDAV server
     or a subscription to an iCalendar file (ADR 0044). The address and the
     password are write-only: once stored, only the host shows, and an empty
     field keeps what is stored. -->
<script lang="ts">
  import { untrack } from "svelte";

  import { type CalendarAccount, CalendarAccountKind } from "../../gen/pinna/v1/assistant_pb.ts";
  import { assistant } from "../../lib/assistant.svelte.ts";
  import { CALENDAR_KIND } from "../../lib/assistant.ts";
  import { device } from "../../lib/device.svelte.ts";
  import Dropdown from "../../lib/Dropdown.svelte";
  import Icon from "../../lib/Icon.svelte";

  const KINDS = [
    { id: "caldav", label: "CalDAV" },
    { id: "subscription", label: "Subscription" },
  ];

  let { account, onclose }: { account?: CalendarAccount; onclose: () => void } = $props();

  const live = $derived(device.link === "live");
  const id = $derived(account ? `cal-account-${account.id}` : "cal-account-new");
  const adding = $derived(!account);

  // The form starts from the account as it was when it opened.
  const start = untrack(() => account);
  let kind = $state(start?.kind === CALENDAR_KIND.subscription ? "subscription" : "caldav");
  let user = $state(start?.user ?? "");
  let url = $state("");
  let password = $state("");
  let error = $state<string | null>(null);
  let saving = $state(false);
  /** Something was typed or Add was pressed: what is missing shows from now on. */
  let touched = $state(false);
  const isCalDav = $derived(kind === "caldav");
  const typedUrl = $derived(url.trim());
  // Said before saving, not only on the saved account.
  const plainHttp = $derived(/^http:\/\//i.test(typedUrl));
  // A password belongs to the address and the user name it was typed for.
  const passwordNeeded = $derived(isCalDav && (adding || !!typedUrl || user.trim() !== (start?.user ?? "")));
  const ready = $derived(
    (!adding || !!typedUrl) && (!isCalDav || !!user.trim()) && (!passwordNeeded || !!password),
  );
  // What is left to enter, named field by field.
  const missing = $derived.by(() => {
    if (adding && !typedUrl) return isCalDav ? "Enter the server address." : "Enter the calendar address.";
    if (isCalDav && !user.trim()) return "Enter the user name.";
    if (passwordNeeded && !password) return adding ? "Enter the password." : "Enter the password for the new address or user name.";
    return "";
  });

  function edited() {
    error = null;
    touched = true;
  }

  async function save() {
    saving = true;
    error = await assistant.setCalendarAccount(
      {
        id: account?.id ?? "",
        revision: account?.revision ?? 0n,
        kind: isCalDav ? CalendarAccountKind.CALDAV : CalendarAccountKind.SUBSCRIPTION,
        url: typedUrl || undefined,
        user: isCalDav ? user.trim() : "",
        password: isCalDav && password ? password : undefined,
      },
      account ? "Saved" : "Calendar account added",
    );
    saving = false;
    if (!error) onclose();
  }
</script>

<form
  class="pn-row is-stack"
  aria-label={account ? `Change the account on ${account.host}` : "Add a calendar account"}
  onsubmit={(e) => {
    e.preventDefault();
    touched = true;
    if (ready && !assistant.busy) void save();
  }}
>
  <div class="form">
    <div class="pn-field">
      <span id="{id}-kind-label" class="pn-field-label">Kind</span>
      <Dropdown
        id="{id}-kind"
        value={kind}
        options={KINDS}
        choose={(v) => {
          // An address of one kind is no use as the other.
          if (v !== kind) url = "";
          kind = v;
          error = null;
        }}
        disabled={!live || !!account}
        labelledby="{id}-kind-label"
        describedby="{id}-kind-hint"
      />
      <span id="{id}-kind-hint" class="pn-field-hint">
        {#if account}An account keeps its kind. To change it, remove the account and add it again.{/if}
        {#if isCalDav}
          iCloud: https://caldav.icloud.com, your Apple Account email address and an app-specific password from
          account.apple.com. Fastmail: https://caldav.fastmail.com, your email address and an app password with calendar
          access. Google Calendar takes no app password over CalDAV: add it as a subscription.
        {:else}
          Google Calendar and Outlook: copy the calendar's secret address in iCal format from its settings.
        {/if}
      </span>
    </div>
    {#if isCalDav}
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-url">Server address</label>
        <input
          id="{id}-url"
          class="pn-input is-mono"
          type="text"
          inputmode="url"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          placeholder="https://caldav.icloud.com"
          bind:value={url}
          disabled={!live}
          aria-describedby="{id}-url-hint"
          oninput={edited}
        />
        <span id="{id}-url-hint" class="pn-field-hint">
          {account
            ? "Leave it empty to keep the saved address. A new address needs its password again."
            : "The whole address, starting with https://."}
        </span>
        {#if plainHttp}
          <span class="pn-field-hint caution">This address is plain http: the password crosses the network unencrypted.</span>
        {/if}
      </div>
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-user">User name</label>
        <input
          id="{id}-user"
          class="pn-input"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          bind:value={user}
          disabled={!live}
          oninput={edited}
        />
      </div>
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-password">Password</label>
        <input
          id="{id}-password"
          class="pn-input"
          type="password"
          autocomplete="new-password"
          bind:value={password}
          disabled={!live}
          aria-describedby="{id}-password-hint"
          oninput={edited}
        />
        <span id="{id}-password-hint" class="pn-field-hint">
          {account ? "Leave it empty to keep the saved password." : "An app password, not your main password."}
        </span>
      </div>
    {:else}
      <div class="pn-field">
        <label class="pn-field-label" for="{id}-url">Calendar address</label>
        <input
          id="{id}-url"
          class="pn-input is-mono"
          type="text"
          inputmode="url"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          placeholder="webcal://… or https://….ics"
          bind:value={url}
          disabled={!live}
          aria-describedby="{id}-url-hint"
          oninput={edited}
        />
        <span id="{id}-url-hint" class="pn-field-hint">
          {account
            ? "Leave it empty to keep the saved address."
            : "The whole address. The satellite keeps it and shows only its host."}
        </span>
        {#if plainHttp}
          <span class="pn-field-hint caution">This address is plain http: it crosses the network unencrypted.</span>
        {/if}
      </div>
    {/if}
    {#if missing && touched}<span id="{id}-missing" class="pn-field-hint missing">{missing}</span>{/if}
    {#if error}<span class="pn-field-error" role="alert"><Icon name="alert" />{error}</span>{/if}
    <div class="actions">
      <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || assistant.busy || !ready}>
        {saving ? "Finding calendars…" : account ? "Save" : "Add"}
      </button>
      <button class="pn-btn" type="button" onclick={onclose}>Cancel</button>
    </div>
  </div>
</form>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }
  /* Belongs to the fields above it, not to the form's next row. */
  .missing {
    margin-top: calc(-1 * var(--space-3));
  }
  .caution {
    color: var(--caution);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
</style>
