<!-- Assistant › Tools: what the brain and MCP clients may do on the
     satellite, the owner's radio stations, and Pinna's own MCP server. The
     switches apply to the brain and to /mcp alike. -->
<script lang="ts">
  import { onMount } from "svelte";

  import { assistant } from "../../lib/assistant.svelte.ts";
  import {
    BRAIN_TOOLS,
    brainLeftOut,
    brainToolsOn,
    MANY_TOOLS,
    delegation,
    isStandalone,
    mcpAddress,
    mcpStatus,
    switchesSummary,
    toolLabel,
    toolOn,
    toolReach,
    toolTopics,
    webSearchBlocked,
    webSearchNote,
  } from "../../lib/assistant.ts";
  import Confirm from "../../lib/Confirm.svelte";
  import { copyText } from "../../lib/copy.ts";
  import { device } from "../../lib/device.svelte.ts";
  import Group from "../../lib/Group.svelte";
  import Icon from "../../lib/Icon.svelte";
  import { network } from "../../lib/network.svelte.ts";
  import SwitchRow from "../../lib/SwitchRow.svelte";
  import { toasts } from "../../lib/toast.svelte.ts";
  import { shortUrl, when } from "../../lib/view.ts";
  import McpServerForm from "./McpServerForm.svelte";
  import ServerTools from "./ServerTools.svelte";

  const s = $derived(device.status);
  const live = $derived(device.link === "live");
  const view = $derived(assistant.view);
  const standalone = $derived(isStandalone(s));

  onMount(() => void assistant.load());
  $effect(() => network.watch());

  async function setTool(name: string, on: boolean) {
    const refused = await assistant.update({ tools: { on: { ...view?.tools, [name]: on } } }, on ? "Tool on" : "Tool off");
    if (refused) toasts.show(refused, "danger");
  }
  const brainTools = $derived(view ? brainToolsOn(view) : 0);
  const leftOut = $derived(view ? brainLeftOut(view) : new Map<string, number>());

  // The web search switch reads off, and can't be turned on, while the
  // brain can't search (ADR 0017); the stored switch stays as it is.
  const searchBlocked = $derived(view ? webSearchBlocked(view) : null);
  const shownOn = (t: { name: string; offByDefault: boolean }) =>
    !(t.name === "web_search" && searchBlocked) && toolOn(view?.tools ?? {}, t);

  // Pinna's tools by topic, each folded until opened.
  const topics = $derived(toolTopics(view?.deviceTools ?? []));
  let openTopics = $state(new Set<number>());
  function toggleTopic(key: number) {
    const next = new Set(openTopics);
    if (!next.delete(key)) next.add(key);
    openTopics = next;
  }

  // The stations are saved as a whole list.
  let stationName = $state("");
  let stationUrl = $state("");
  let stationError = $state<string | null>(null);
  async function saveStations(stations: { name: string; url: string }[], done: string) {
    stationError = await assistant.update({ stations: { stations } }, done);
    return !stationError;
  }
  // The form shows once Add is pressed, as a server's does.
  let addingStation = $state(false);
  let stationField = $state<HTMLInputElement>();
  $effect(() => {
    if (addingStation) stationField?.focus();
  });
  function closeStationForm() {
    addingStation = false;
    stationName = "";
    stationUrl = "";
    stationError = null;
  }
  async function addStation() {
    const list = (view?.stations ?? []).map(({ name, url }) => ({ name, url }));
    const added = { name: stationName.trim(), url: stationUrl.trim() };
    if (await saveStations([...list, added], `${added.name} added`)) closeStationForm();
  }
  // The station Remove asked about; it goes once the dialog confirms.
  let removing = $state("");
  let removeOpen = $state(false);
  function removeStation(name: string) {
    const list = (view?.stations ?? []).filter((x) => x.name !== name).map(({ name, url }) => ({ name, url }));
    return saveStations(list, `${name} removed`);
  }

  // The owner's MCP servers: offered only to a brain the satellite runs the
  // tools for, not to an agent, which has its own.
  const agentBrain = $derived(!!view && delegation(view) === "hand-off");
  /** The server whose tools the dialog shows, or null. */
  let toolsOf = $state<string | null>(null);
  /** The server being changed, "new" while one is added, or null. */
  let editing = $state<string | null>(null);
  let serverError = $state<string | null>(null);
  async function setEnabled(id: string, revision: bigint, name: string, enabled: boolean) {
    serverError = await assistant.setMcpServer({ id, revision, name, enabled }, enabled ? `${name} on` : `${name} off`);
  }

  const address = $derived(s ? mcpAddress(location, network.ipv4 ?? undefined, s.name) : "");
  async function copyAddress() {
    await copyText(address);
    toasts.show("Copied the address");
  }
</script>

{#if view && s}
  <Group title="Pinna's tools">
    {#snippet foot()}
      Each switch applies to the brain and to MCP clients alike. A tool that is off isn't offered, and is refused if
      asked for anyway.{agentBrain ? " The brain is an agent and calls none of them: only MCP clients do." : ""}
    {/snippet}
    {#each topics as tp (tp.key)}
      {@const open = openTopics.has(tp.key)}
      <button
        class="pn-row"
        type="button"
        aria-expanded={open}
        aria-controls="topic-{tp.key}"
        onclick={() => toggleTopic(tp.key)}
      >
        <span class="pn-row-text"><span class="pn-row-label">{tp.title}</span></span>
        <span class="pn-row-value">
          {switchesSummary(tp.tools.map((t) => ({ label: toolLabel(t.name), on: shownOn(t) })))}
        </span>
        <Icon name={open ? "chevron-down" : "chevron-right"} class="pn-icon pn-row-chev" />
      </button>
      {#if open}
        <div id="topic-{tp.key}" class="pn-row-children" role="group" aria-label={tp.title}>
          {#each tp.tools as t (t.name)}
            {@const search = t.name === "web_search"}
            {@const blocked = search ? searchBlocked : null}
            <SwitchRow
              id="tool-{t.name}"
              label={toolLabel(t.name)}
              checked={shownOn(t)}
              disabled={!live || !!blocked}
              busy={assistant.busy}
              hint={[t.description, ...(blocked ? [blocked] : [toolReach(t), search ? webSearchNote(view) : ""])]
                .filter(Boolean)
                .join(" ")}
              toggle={(on) => setTool(t.name, on)}
            />
          {/each}
        </div>
      {/if}
    {/each}
  </Group>

  {#snippet serversFoot()}
    The brain can call the tools of MCP servers on your network next to Pinna's. Saving one asks it for its tools; a server
    that doesn't answer is left out of a request. A server that lists more than {MANY_TOOLS} tools is added with them off. The
    brain takes at most {BRAIN_TOOLS} tools in a request, Pinna's first. At most 8 servers.
  {/snippet}
  {#if !agentBrain && brainTools > BRAIN_TOOLS}
    <div class="pn-notice" data-tone="caution">
      <Icon name="alert" class="pn-icon pn-notice-icon" />
      <div class="pn-notice-body">
        <p class="pn-notice-title">{brainTools} tools are on</p>
        <p>
          The brain takes {BRAIN_TOOLS}: Pinna's first, then your servers' in the order below, so the last {brainTools -
            BRAIN_TOOLS} are left out. Switch some off.
        </p>
      </div>
    </div>
  {/if}
  <Group title="Your MCP servers" foot={agentBrain ? undefined : serversFoot}>
    {#if agentBrain}
      <div class="pn-row">
        <span class="pn-row-hint">
          The brain is an agent: it brings tools of its own, so the satellite offers it none of these. Its MCP servers
          are set up on the agent.
        </span>
      </div>
    {:else}
      {#each view.mcpServers as srv (srv.id)}
        {#if editing === srv.id}
          <McpServerForm server={srv} onclose={() => (editing = null)} />
        {:else}
          {@const status = mcpStatus(srv, view.tools)}
          {@const out = srv.enabled ? (leftOut.get(srv.id) ?? 0) : 0}
          <div class="pn-row server">
            <div class="pn-row-text">
              <label id="mcp-{srv.id}-label" class="pn-row-label server-name" for="mcp-{srv.id}">{srv.name}</label>
              <span id="mcp-{srv.id}-hint" class="pn-row-hint"
                >On {srv.host} · <span class={status.failed ? "problem" : "count"}>{status.text}</span
                >{#if out}{" · "}<span class="left-out">{out} left out</span>{/if}</span
              >
            </div>
            <div class="actions">
              {#if srv.enabled && srv.listed.length}
                <button
                  class="pn-btn pn-btn-sm"
                  type="button"
                  disabled={editing !== null}
                  aria-label="Tools of {srv.name}"
                  onclick={() => (toolsOf = srv.id)}>Tools…</button
                >
              {/if}
              <button
                class="pn-btn pn-btn-sm"
                type="button"
                disabled={!live || editing !== null}
                aria-label="Change {srv.name}"
                onclick={() => {
                  serverError = null;
                  editing = srv.id;
                }}>Change</button
              >
              <button
                id="mcp-{srv.id}"
                class="pn-switch-control"
                role="switch"
                aria-checked={srv.enabled}
                aria-labelledby="mcp-{srv.id}-label"
                aria-describedby="mcp-{srv.id}-hint"
                disabled={!live}
                aria-disabled={assistant.busy || undefined}
                onclick={() => {
                  if (!assistant.busy) void setEnabled(srv.id, srv.revision, srv.name, !srv.enabled);
                }}
              ></button>
            </div>
          </div>
        {/if}
      {/each}
      {#if serverError}
        <div class="pn-row">
          <span class="pn-field-error" role="alert"><Icon name="alert" />{serverError}</span>
        </div>
      {/if}
      {#if editing === "new"}
        <McpServerForm onclose={() => (editing = null)} />
      {:else if view.mcpServers.length < 8}
        <div class="pn-row">
          <div class="pn-row-text">
            <span class="pn-row-label">{view.mcpServers.length ? "Add another server" : "Add a server"}</span>
            <span class="pn-row-hint">By its address, and a sign-in if it needs one</span>
          </div>
          <button
            class="pn-btn pn-btn-sm"
            type="button"
            disabled={!live || editing !== null}
            onclick={() => {
              serverError = null;
              editing = "new";
            }}>Add…</button
          >
        </div>
      {/if}
    {/if}
  </Group>

  <Group title="Radio stations">
    {#snippet foot()}
      The brain plays these by name (“play the jazz station”) and can search for others on radio-browser.info. At
      most 50.
    {/snippet}
    {#each view.stations as st (st.name)}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label">{st.name}</span>
          <span class="pn-row-hint url" title={st.url}>{shortUrl(st.url)}</span>
        </div>
        <button
          class="pn-btn pn-btn-quiet pn-btn-sm"
          type="button"
          disabled={!live}
          aria-disabled={assistant.busy || undefined}
          aria-label="Remove {st.name}"
          onclick={() => {
            if (assistant.busy) return;
            removing = st.name;
            removeOpen = true;
          }}>Remove</button
        >
      </div>
    {/each}
    {#if addingStation}
      <form
        class="pn-row is-stack"
        aria-label="Add a station"
        onsubmit={(e) => {
          e.preventDefault();
          void addStation();
        }}
      >
        <div class="station">
          <div class="pn-field">
            <label class="pn-field-label" for="station-name">Name</label>
            <input
              id="station-name"
              class="pn-input"
              autocomplete="off"
              maxlength="60"
              placeholder="Radio Eins"
              bind:this={stationField}
              bind:value={stationName}
              disabled={!live}
              oninput={() => (stationError = null)}
            />
          </div>
          <div class="pn-field">
            <label class="pn-field-label" for="station-url">Stream address</label>
            <input
              id="station-url"
              class="pn-input is-mono"
              type="text"
              inputmode="url"
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              placeholder="https://example.org/stream.mp3"
              bind:value={stationUrl}
              disabled={!live}
              oninput={() => (stationError = null)}
            />
          </div>
        </div>
        {#if stationError}<span class="pn-field-error" role="alert"><Icon name="alert" />{stationError}</span>{/if}
        <div class="form-actions">
          <button
            class="pn-btn pn-btn-primary"
            type="submit"
            disabled={!live || assistant.busy || !stationName.trim() || !stationUrl.trim()}
          >
            Add station
          </button>
          <button class="pn-btn" type="button" onclick={closeStationForm}>Cancel</button>
        </div>
      </form>
    {:else if view.stations.length < 50}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label">{view.stations.length ? "Add another station" : "Add a station"}</span>
          <span class="pn-row-hint">By its name and stream address</span>
        </div>
        <button class="pn-btn pn-btn-sm" type="button" disabled={!live} onclick={() => (addingStation = true)}
          >Add…</button
        >
      </div>
    {/if}
  </Group>
  <Confirm
    bind:open={removeOpen}
    title="Remove {removing}?"
    action="Remove"
    danger
    confirm={() => removeStation(removing)}
  >
    <p>The brain can no longer play it by name. To get it back, add it again with its address.</p>
  </Confirm>
  {#if toolsOf}
    <ServerTools id={toolsOf} onclose={() => (toolsOf = null)} />
  {/if}

  <Group title="Pinna as an MCP server">
    {#snippet foot()}
      Agents and apps that speak MCP can use Pinna's tools over your network, without a password, as this dashboard
      is. Pinna answers them in standalone mode only.
    {/snippet}
    <div class="pn-row is-stack">
      <div class="pn-row-text">
        <span class="pn-row-label">Address</span>
        <div class="address">
          <span class="is-mono">{address}</span>
          <button
            class="pn-btn pn-btn-quiet pn-btn-sm"
            type="button"
            onclick={copyAddress}
            aria-label="Copy the MCP address"
          >
            <Icon name="copy" />Copy
          </button>
        </div>
        <span class="pn-row-hint">
          {standalone ? "Enter it in the MCP client's settings." : "It answers once standalone mode is on."}
        </span>
      </div>
    </div>
    {#each view.agents as a (`${a.name} ${a.address}`)}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-row-label">{a.name || "A client without a name"}</span>
          <span class="pn-row-hint">From {a.address}, last called</span>
        </div>
        <span class="pn-row-value">{when(Number(a.lastSeenUnixMs), new Date(device.now))}</span>
      </div>
    {:else}
      <div class="pn-row">
        <span class="pn-row-hint">No MCP client has called since the satellite started.</span>
      </div>
    {/each}
  </Group>
{:else if assistant.error}
  <div class="pn-notice" data-tone="danger" role="alert">
    <Icon name="alert" class="pn-icon pn-notice-icon" />
    <div class="pn-notice-body">
      <p class="pn-notice-title">The tools couldn't be read</p>
      <p>{assistant.error}</p>
      <div><button class="pn-btn" type="button" onclick={() => assistant.load()}>Try again</button></div>
    </div>
  </div>
{:else}
  <span class="pn-skeleton" style:height="320px"></span>
{/if}

<style>
  .problem {
    color: var(--danger);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .station {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3) var(--space-4);
  }
  @media (min-width: 640px) {
    .station {
      grid-template-columns: minmax(0, 1fr) minmax(0, 2fr);
    }
  }
  .url {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }
  .server-name {
    font-family: var(--font-mono);
  }
  .count {
    white-space: nowrap;
  }
  .left-out {
    color: var(--caution);
    font-weight: 650;
    white-space: nowrap;
  }
  .actions {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-2);
  }
  .form-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  /* On a phone a server's buttons go under its name and host. */
  @media (max-width: 480px) {
    .server {
      flex-wrap: wrap;
    }
    .server .pn-row-text {
      flex-basis: 100%;
    }
    .server .actions {
      width: 100%;
      justify-content: flex-end;
    }
  }
  .address {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-1) var(--space-3);
  }
  .is-mono {
    min-width: 0;
    font-family: var(--font-mono);
    font-size: 14px;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
</style>
