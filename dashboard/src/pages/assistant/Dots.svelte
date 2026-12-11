<!-- Assistant › ChatGPT Dots (ADR 0050): the link to a dotdot bridge on a
     computer in your home, the call buttons, and the settings: the bridge's
     address and token, the wake word and the Action button that start a call,
     and the call's limits. The token is write-only. Switches and the wake word
     apply at once, as everywhere in the dashboard; the address, the token and
     the limits wait for Save. Read every 2 s while the page shows. -->
<script lang="ts">
  import type { SecretEdit } from "../../lib/assistant.ts";
  import type { DotsEdit } from "../../lib/dots.svelte.ts";
  import { device } from "../../lib/device.svelte.ts";
  import { dots } from "../../lib/dots.svelte.ts";
  import {
    LIMITS,
    addressProblem,
    errorAdvice,
    errorText,
    inCall,
    inRange,
    lastConnectedText,
    linkText,
    phaseText,
    wakeWordChoices,
  } from "../../lib/dots.ts";
  import Group from "../../lib/Group.svelte";
  import Icon from "../../lib/Icon.svelte";
  import SecretField from "../../lib/SecretField.svelte";
  import Select from "../../lib/Select.svelte";
  import SwitchRow from "../../lib/SwitchRow.svelte";

  $effect(() => dots.watch());

  const live = $derived(device.link === "live");
  const saved = $derived(dots.settings);
  const status = $derived(dots.status ?? undefined);
  const now = $derived(new Date(device.now));
  const muted = $derived(!!device.status?.muted);

  // The form starts from the saved settings. A field you have edited keeps its
  // text when another change (a switch, another dashboard) saves new settings.
  let url = $state("");
  let token = $state<SecretEdit>({ kind: "keep" });
  let idle = $state(90);
  let maxCall = $state(1800);
  let reconnectMax = $state(30);
  let loaded: { url: string; idle: number; maxCall: number; reconnectMax: number } | null = null;
  let refusal = $state<string | null>(null);
  let bridgeRefusal = $state<string | null>(null);
  let limitsRefusal = $state<string | null>(null);

  $effect(() => {
    if (!saved) return;
    const next = { url: saved.url, idle: saved.idleTimeoutS, maxCall: saved.maxCallS, reconnectMax: saved.reconnectMaxS };
    if (!loaded || url === loaded.url) url = next.url;
    if (!loaded || idle === loaded.idle) idle = next.idle;
    if (!loaded || maxCall === loaded.maxCall) maxCall = next.maxCall;
    if (!loaded || reconnectMax === loaded.reconnectMax) reconnectMax = next.reconnectMax;
    loaded = next;
  });

  const urlProblem = $derived(url.trim() || saved?.enabled ? addressProblem(url) : null);
  const addressChanged = $derived(!!saved && url.trim() !== saved.url);
  const tokenStored = $derived(!!saved?.tokenSet && !addressChanged);
  const limitsOk = $derived(
    inRange(idle, LIMITS.idle) && inRange(maxCall, LIMITS.maxCall) && inRange(reconnectMax, LIMITS.reconnectMax),
  );
  const choices = $derived(
    wakeWordChoices(
      device.status?.settings?.wakeWords ?? [],
      device.status?.wakeWord?.available ?? [],
      saved?.wakeWord ?? "",
    ),
  );
  const lastError = $derived(status?.lastError);

  /** The saved settings with `change` on top: what a switch or the wake word sends. */
  function savedWith(change: Partial<DotsEdit>): DotsEdit | null {
    if (!saved) return null;
    return {
      enabled: saved.enabled,
      url: saved.url,
      token: undefined,
      clearToken: false,
      wakeWord: saved.wakeWord,
      actionButton: saved.actionButton,
      idleTimeoutS: saved.idleTimeoutS,
      maxCallS: saved.maxCallS,
      reconnect: saved.reconnect,
      reconnectMaxS: saved.reconnectMaxS,
      ...change,
    };
  }

  async function apply(change: Partial<DotsEdit>) {
    const edit = savedWith(change);
    if (edit) refusal = await dots.save(edit);
  }

  async function saveBridge(e: SubmitEvent) {
    e.preventDefault();
    const edit = savedWith({
      url: url.trim(),
      token: token.kind === "set" ? token.value.trim() : undefined,
      clearToken: token.kind === "clear",
    });
    if (!edit) return;
    bridgeRefusal = await dots.save(edit);
    if (!bridgeRefusal) token = { kind: "keep" };
  }

  async function saveLimits(e: SubmitEvent) {
    e.preventDefault();
    const edit = savedWith({ idleTimeoutS: idle, maxCallS: maxCall, reconnectMaxS: reconnectMax });
    if (edit) limitsRefusal = await dots.save(edit);
  }
</script>

{#if dots.loadError && !saved}
  <Group title="ChatGPT Dots">
    <div class="pn-row">
      <span class="pn-field-error" role="alert"><Icon name="alert" />{dots.loadError}</span>
    </div>
  </Group>
{:else if saved}
  <Group title="Call">
    {#snippet foot()}
      Pinna is not affiliated with OpenAI. The call runs in a browser signed in to your ChatGPT account on the
      bridge's computer; anyone who can start a call here talks to that account.
    {/snippet}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label" role="status">{phaseText(status, now)}</span>
        <span class="pn-row-hint">{linkText(status)}. {lastConnectedText(status, now)}.</span>
      </div>
      {#if inCall(status)}
        <button class="pn-btn" type="button" disabled={!live || !!dots.running} onclick={() => dots.end()}>
          End call
        </button>
      {:else}
        <button
          class="pn-btn pn-btn-primary"
          type="button"
          disabled={!live || !!dots.running || !saved.enabled || muted}
          onclick={() => dots.start()}
        >
          Start call
        </button>
      {/if}
    </div>
    {#if muted && saved.enabled}
      <div class="pn-row">
        <span class="pn-row-hint">The microphones are off. Turn them on to start a call.</span>
      </div>
    {/if}
    {#if lastError}
      <div class="pn-row">
        <div class="pn-row-text">
          <span class="pn-field-error" role="alert"><Icon name="alert" />{errorText(lastError, now)}</span>
          <span class="pn-row-hint">{errorAdvice(lastError)}</span>
        </div>
      </div>
    {/if}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">Check the link</span>
        {#if dots.lastTest?.ok}
          <span class="pn-row-hint" role="status">
            The bridge answered in {dots.lastTest.roundTripMs} ms{dots.lastTest.backend
              ? ` (${dots.lastTest.backend})`
              : ""}.
          </span>
        {:else if dots.lastTest?.error}
          <span class="pn-field-error" role="alert"><Icon name="alert" />{dots.lastTest.error.message}</span>
        {:else}
          <span class="pn-row-hint">Connects with the saved settings and measures a round trip.</span>
        {/if}
      </div>
      <button class="pn-btn" type="button" disabled={!live || !!dots.running || !saved.enabled} onclick={() => dots.test()}>
        {dots.running === "test" ? "Checking…" : "Check"}
      </button>
    </div>
  </Group>

  <Group title="Assistant">
    {#snippet foot()}
      Home Assistant and standalone mode work as before. Save the bridge's address and token below before you turn
      ChatGPT Dots on.
    {/snippet}
    <SwitchRow
      id="dots-enabled"
      label="ChatGPT Dots"
      hint="Keeps a link to the bridge, ready for a call."
      checked={saved.enabled}
      disabled={!live}
      busy={!!dots.running}
      toggle={(on) => apply({ enabled: on })}
    />
    <Select
      id="dots-wake-word"
      label="Wake word"
      hint="Add your own word, such as Hey Dot, on the Wake words page first."
      value={saved.wakeWord}
      options={choices}
      disabled={!live || !!dots.running}
      choose={(id) => apply({ wakeWord: id })}
    />
    <SwitchRow
      id="dots-action"
      label="Action button"
      hint="A press starts a call when nothing else is going on. A press during a call always ends it."
      checked={saved.actionButton}
      disabled={!live}
      busy={!!dots.running}
      toggle={(on) => apply({ actionButton: on })}
    />
    <SwitchRow
      id="dots-reconnect"
      label="Reconnect"
      hint="Connects again after the link drops, waiting longer after each failure."
      checked={saved.reconnect}
      disabled={!live}
      busy={!!dots.running}
      toggle={(on) => apply({ reconnect: on })}
    />
    {#if refusal}
      <div class="pn-row">
        <span class="pn-field-error" role="alert"><Icon name="alert" />{refusal}</span>
      </div>
    {/if}
  </Group>

  <Group title="Bridge">
    {#snippet foot()}
      The bridge is dotdot on a computer in your home. Use wss://, or ws:// to an address on your LAN or Tailscale
      network: the satellite refuses ws:// to anywhere else.
    {/snippet}
    <form class="pn-row is-stack" onsubmit={saveBridge}>
      <div class="form">
        <div class="pn-field" data-invalid={urlProblem ? "" : undefined}>
          <label class="pn-field-label" for="dots-url">Bridge address</label>
          <input
            id="dots-url"
            class="pn-input is-mono"
            type="text"
            inputmode="url"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            placeholder="ws://100.64.0.5:8765/ws"
            bind:value={url}
            disabled={!live}
            aria-invalid={urlProblem ? "true" : undefined}
            aria-describedby={urlProblem ? "dots-url-error" : undefined}
          />
          {#if urlProblem}
            <span id="dots-url-error" class="pn-field-error" role="alert"><Icon name="alert" />{urlProblem}</span>
          {/if}
        </div>
        <SecretField
          id="dots-token"
          label="Token"
          stored={tokenStored}
          shown="set ••••{saved.tokenLast4}"
          bind:edit={token}
          hint={addressChanged && saved.tokenSet
            ? "A new address needs the token again."
            : "DOTDOT_TOKEN from the bridge's .env file."}
          disabled={!live}
        />
        {#if bridgeRefusal}<span class="pn-field-error" role="alert"><Icon name="alert" />{bridgeRefusal}</span>{/if}
        <div class="actions">
          <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || !!dots.running || !!urlProblem}>
            {dots.running === "save" ? "Saving…" : "Save"}
          </button>
        </div>
      </div>
    </form>
  </Group>

  <Group title="Limits">
    <form class="pn-row is-stack" onsubmit={saveLimits}>
      <div class="form">
        <div class="pn-field">
          <label class="pn-field-label" for="dots-idle">Idle time (seconds)</label>
          <input id="dots-idle" class="pn-input short" type="number" min={LIMITS.idle.min} max={LIMITS.idle.max} bind:value={idle} disabled={!live} />
          <span class="pn-field-hint">A call in which nobody speaks for this long ends. {LIMITS.idle.min} to {LIMITS.idle.max}.</span>
        </div>
        <div class="pn-field">
          <label class="pn-field-label" for="dots-max">Longest call (seconds)</label>
          <input id="dots-max" class="pn-input short" type="number" min={LIMITS.maxCall.min} max={LIMITS.maxCall.max} bind:value={maxCall} disabled={!live} />
          <span class="pn-field-hint">{LIMITS.maxCall.min} to {LIMITS.maxCall.max}.</span>
        </div>
        <div class="pn-field">
          <label class="pn-field-label" for="dots-reconnect-max">Longest wait between attempts (seconds)</label>
          <input id="dots-reconnect-max" class="pn-input short" type="number" min={LIMITS.reconnectMax.min} max={LIMITS.reconnectMax.max} bind:value={reconnectMax} disabled={!live} />
          <span class="pn-field-hint">{LIMITS.reconnectMax.min} to {LIMITS.reconnectMax.max}.</span>
        </div>
        {#if limitsRefusal}<span class="pn-field-error" role="alert"><Icon name="alert" />{limitsRefusal}</span>{/if}
        <div class="actions">
          <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || !!dots.running || !limitsOk}>
            {dots.running === "save" ? "Saving…" : "Save"}
          </button>
        </div>
      </div>
    </form>
  </Group>
{/if}

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .short {
    max-width: 12ch;
  }
</style>
