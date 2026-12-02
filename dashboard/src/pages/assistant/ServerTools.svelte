<!-- One MCP server's tools in a dialog (pn-dialog is-sheet): a search, the
     All, On and Off filter, a switch each, and turning those shown on or off
     at once. It reads the server from the live view, and closes when the
     server goes, is switched off or lists no tools. -->
<script lang="ts">
  import { onMount } from "svelte";

  import { assistant } from "../../lib/assistant.svelte.ts";
  import { BRAIN_TOOLS, brainLeftOut, filterTools, MANY_TOOLS, mcpToolOn } from "../../lib/assistant.ts";
  import Confirm from "../../lib/Confirm.svelte";
  import { device } from "../../lib/device.svelte.ts";
  import Icon from "../../lib/Icon.svelte";
  import SwitchRow from "../../lib/SwitchRow.svelte";
  import { toasts } from "../../lib/toast.svelte.ts";

  let { id, onclose }: { id: string; onclose: () => void } = $props();

  const live = $derived(device.link === "live");
  const view = $derived(assistant.view);
  const srv = $derived(view?.mcpServers.find((s) => s.id === id));
  const switches = $derived(view?.tools ?? {});

  let dialog = $state<HTMLDialogElement>();
  let heading = $state<HTMLElement>();
  onMount(() => {
    dialog?.showModal();
    // The heading, not the search: on a phone the keyboard would cover the list.
    heading?.focus();
  });
  $effect(() => {
    if (!srv || !srv.enabled || !srv.listed.length) dialog?.close();
  });

  let query = $state("");
  let show = $state<"all" | "on" | "off">("all");

  /** A tool's own name: the dialog's title already names the server. */
  function ownName(name: string) {
    const prefix = `${(srv?.name ?? "").replaceAll("-", "_")}_`;
    return name.startsWith(prefix) ? name.slice(prefix.length) : name;
  }
  const listed = $derived(srv?.listed ?? []);
  const shown = $derived(filterTools(listed, switches, query, show, ownName));
  const on = $derived(listed.filter((t) => mcpToolOn(switches, t.name)).length);
  const shownOn = $derived(shown.filter((t) => mcpToolOn(switches, t.name)).length);
  const leftOut = $derived(view ? (brainLeftOut(view).get(id) ?? 0) : 0);
  const everything = $derived(shown.length === listed.length);

  async function save(next: Record<string, boolean>, done: string) {
    const refused = await assistant.update({ tools: { on: { ...switches, ...next } } }, done);
    if (refused) toasts.show(refused, "danger");
  }
  function setTool(name: string, value: boolean) {
    return save({ [name]: value }, value ? "Tool on" : "Tool off");
  }
  function setShown(value: boolean) {
    const names = shown.filter((t) => mcpToolOn(switches, t.name) !== value).map((t) => t.name);
    const done = `${names.length} ${names.length === 1 ? "tool" : "tools"} turned ${value ? "on" : "off"}`;
    return save(Object.fromEntries(names.map((n) => [n, value])), done);
  }
  /** "Turn all on", or after a search "Turn these 5 on" or "Turn this one on". */
  function bulkLabel(value: "on" | "off") {
    if (everything) return `Turn all ${value}`;
    return shown.length === 1 ? `Turn this one ${value}` : `Turn these ${shown.length} ${value}`;
  }
  // Turning on more than MANY_TOOLS at once asks first.
  let manyOpen = $state(false);
  const turningOn = $derived(shown.length - shownOn);
  function askShownOn() {
    if (turningOn > MANY_TOOLS) manyOpen = true;
    else void setShown(true);
  }
</script>

<dialog bind:this={dialog} class="pn-dialog is-sheet" aria-labelledby="server-tools-title" onclose={onclose}>
  {#if srv}
    <div class="pn-dialog-head">
      <div class="title">
        <h2 id="server-tools-title" class="pn-type-heading" tabindex="-1" bind:this={heading}>
          <span class="name">{srv.name}</span>'s tools
        </h2>
        <p>
          {on} of {listed.length} on.
          {#if !on && listed.length > MANY_TOOLS}
            It lists more than {MANY_TOOLS}, so they started off. Turn on the few the brain needs.
          {/if}
        </p>
      </div>
      {#if leftOut}
        <div class="pn-notice" data-tone="caution">
          <Icon name="alert" class="pn-icon pn-notice-icon" />
          <div class="pn-notice-body">
            <p>
              The brain takes {BRAIN_TOOLS} tools in a request, Pinna's first, so it leaves out the last {leftOut} of these
              that are on. Switch some off here or on another server.
            </p>
          </div>
        </div>
      {/if}
      <div class="find">
        <input
          class="pn-input"
          type="search"
          placeholder="Search"
          aria-label="Search {srv.name}'s tools"
          autocomplete="off"
          spellcheck="false"
          bind:value={query}
        />
        <div class="pn-segmented" role="group" aria-label="Show">
          <button type="button" aria-pressed={show === "all"} onclick={() => (show = "all")}>All</button>
          <button type="button" aria-pressed={show === "on"} onclick={() => (show = "on")}>On</button>
          <button type="button" aria-pressed={show === "off"} onclick={() => (show = "off")}>Off</button>
        </div>
      </div>
    </div>
    <div class="pn-dialog-list" role="group" aria-label="{srv.name}'s tools">
      {#each shown as t (t.name)}
        <SwitchRow
          id="tool-{t.name}"
          label={ownName(t.name)}
          checked={mcpToolOn(switches, t.name)}
          disabled={!live}
          busy={assistant.busy}
          hint={t.description}
          toggle={(value) => setTool(t.name, value)}
        />
      {:else}
        <div class="pn-row">
          <span class="pn-row-hint">
            {#if query.trim()}
              No tool matches “{query.trim()}”{show === "all" ? "" : ` among those that are ${show}`}.
            {:else if show === "on"}
              None of its tools are on.
            {:else}
              All of its tools are on.
            {/if}
          </span>
        </div>
      {/each}
    </div>
    <div class="pn-dialog-actions">
      <!-- aria-disabled, not disabled, so a press keeps the focus. -->
      <button
        class="pn-btn pn-btn-sm"
        type="button"
        disabled={!live || !shown.length}
        aria-disabled={assistant.busy || shownOn === shown.length || undefined}
        onclick={() => {
          if (!assistant.busy && shownOn < shown.length) askShownOn();
        }}>{bulkLabel("on")}</button
      >
      <button
        class="pn-btn pn-btn-sm"
        type="button"
        disabled={!live || !shown.length}
        aria-disabled={assistant.busy || shownOn === 0 || undefined}
        onclick={() => {
          if (!assistant.busy && shownOn > 0) void setShown(false);
        }}>{bulkLabel("off")}</button
      >
      <span class="gap"></span>
      <button class="pn-btn pn-btn-primary" type="button" onclick={() => dialog?.close()}>Done</button>
    </div>
  {/if}
</dialog>
<Confirm bind:open={manyOpen} title="Turn on {turningOn} of {srv?.name}'s tools?" action="Turn on" confirm={() => setShown(true)}>
  <p>
    The brain can then call each of them, including any that change or remove things on the server. It takes at most
    {BRAIN_TOOLS} tools in a request, Pinna's first.
  </p>
</Confirm>

<style>
  .title {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  h2:focus {
    outline: none;
  }
  .name {
    font-family: var(--font-mono);
  }
  .find {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .find .pn-input {
    flex: 1 1 12em;
    min-width: 0;
  }
  .gap {
    flex: 1 1 0;
  }
  /* A server's own descriptions run long; two lines tell the tools apart. */
  .pn-dialog-list :global(.pn-row-hint) {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
</style>
