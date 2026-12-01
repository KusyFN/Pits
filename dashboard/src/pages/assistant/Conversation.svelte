<!-- Assistant › Conversation: the language, the place, what the brain is told,
     follow-ups, the pause that ends a request and the acknowledgment, and a
     box to type a question in. Each setting saves on its own; none needs a
     provider check. -->
<script lang="ts">
  import { Code } from "@connectrpc/connect";
  import { onMount, untrack } from "svelte";

  import { assistant } from "../../lib/assistant.svelte.ts";
  import {
    brainPreset,
    chars,
    failureText,
    isStandalone,
    PROMPT_MAX,
    presetName,
    promptCount,
  } from "../../lib/assistant.ts";
  import Confirm from "../../lib/Confirm.svelte";
  import { device } from "../../lib/device.svelte.ts";
  import { badge } from "../../lib/view.ts";
  import Group from "../../lib/Group.svelte";
  import Icon from "../../lib/Icon.svelte";
  import Slider from "../../lib/Slider.svelte";
  import SwitchRow from "../../lib/SwitchRow.svelte";

  const s = $derived(device.status);
  const live = $derived(device.link === "live");
  const view = $derived(assistant.view);
  const standalone = $derived(isStandalone(s));

  onMount(() => void assistant.load());

  // Each field follows the satellite until someone types in it.
  let language = $state("");
  let languageTouched = $state(false);
  let languageError = $state<string | null>(null);
  $effect(() => {
    if (!languageTouched) language = view?.language ?? "";
  });
  async function saveLanguage() {
    languageError = await assistant.update({ language: language.trim() });
    if (!languageError) languageTouched = false;
  }

  let place = $state("");
  let placeError = $state<string | null>(null);
  async function savePlace(name: string) {
    placeError = await assistant.update({ place: name.trim() }, name.trim() ? "Place found and saved" : "Place cleared");
    if (!placeError) place = "";
  }
  const coords = (lat: number, lon: number) => `${lat.toFixed(2)}, ${lon.toFixed(2)}`;

  // The prompt starts from the voice rules while none of the owner's is set.
  let prompt = $state("");
  let promptTouched = $state(false);
  let promptError = $state<string | null>(null);
  const stored = $derived(view ? (view.prompt ?? view.voiceRules) : "");
  // The version the edit started from: a save from another window since is
  // refused instead of silently replaced.
  let promptBase = $state("");
  // An edit not saved yet comes back after a visit to another page.
  untrack(() => {
    const draft = assistant.promptDraft;
    if (!draft) return;
    prompt = draft.text;
    promptBase = draft.base;
    promptTouched = true;
  });
  $effect(() => {
    if (promptTouched) return;
    prompt = stored;
    promptBase = view?.promptRevision ?? "";
  });
  const tooLong = $derived(chars(prompt) > PROMPT_MAX);
  // Another window saved first: show its prompt, or save this one over it.
  let conflict = $state(false);
  function settled(refused: { sentence: string; code: Code } | null) {
    promptError = refused?.sentence ?? null;
    conflict = refused?.code === Code.Aborted;
    if (!refused) {
      promptTouched = false;
      assistant.promptDraft = null;
    }
  }
  async function savePrompt() {
    // The voice rules typed back in mean the voice rules, which then follow updates.
    const patch = prompt === view?.voiceRules ? { defaultPrompt: true } : { prompt };
    settled(await assistant.updateWithCode({ ...patch, promptRevision: promptBase }));
  }
  function showSaved() {
    conflict = false;
    promptError = null;
    promptTouched = false;
    assistant.promptDraft = null;
  }
  function saveMineOverIt() {
    promptBase = view?.promptRevision ?? "";
    return savePrompt();
  }
  let resetting = $state(false);
  async function resetPrompt() {
    settled(
      await assistant.updateWithCode({ defaultPrompt: true, promptRevision: promptBase }, "Back to the voice rules"),
    );
  }

  // The acknowledgment: what an agent brain says while it thinks.
  let phrase = $state("");
  let phraseTouched = $state(false);
  let ackError = $state<string | null>(null);
  $effect(() => {
    if (!phraseTouched) phrase = view?.ack?.phrase ?? "";
  });
  const agent = $derived(view ? brainPreset(view) : undefined);
  async function saveAck(enabled: boolean, text: string) {
    ackError = await assistant.update({ ack: { enabled, phrase: text.trim() } });
    if (!ackError) phraseTouched = false;
  }

  // The place's time zone, offered when the satellite's differs.
  const zone = $derived(s?.settings?.timeZone || "UTC");
  const placeZone = $derived(view?.place?.timeZone ?? "");
  let zoneError = $state<string | null>(null);
  async function useZone(next: string) {
    zoneError = await device.saveSettings({ timeZone: next }, `Time zone set to ${next}`);
  }

  let question = $state("");
  let askError = $state<string | null>(null);
  // A question's progress, then how it ended. The failure is the status's
  // last one when it changed since the question was asked.
  let asking = $state<{ failedBefore: bigint; leftIdle: boolean } | null>(null);
  let outcome = $state<{ text: string; failed: boolean } | null>(null);
  const IDLE = 1;
  $effect(() => {
    if (!asking || !s) return;
    if (s.phase !== IDLE) {
      asking.leftIdle = true;
      return;
    }
    if (!asking.leftIdle) return;
    const failed = !!s.assistant?.lastError && s.assistant.lastErrorUnixMs !== asking.failedBefore;
    outcome = failed
      ? { text: failureText(s.assistant), failed: true }
      : { text: "Answered aloud on the satellite.", failed: false };
    // A question refused while this one ran is no longer the news.
    askError = null;
    asking = null;
  });
  async function ask() {
    outcome = null;
    const failedBefore = s?.assistant?.lastErrorUnixMs ?? 0n;
    askError = await assistant.askText(question);
    if (!askError) {
      question = "";
      asking = { failedBefore, leftIdle: s?.phase !== IDLE };
    }
  }
</script>

{#if view && s}
  <Group title="Language and place">
    <form
      class="pn-row is-stack"
      onsubmit={(e) => {
        e.preventDefault();
        void saveLanguage();
      }}
    >
      <div class="pn-field" data-invalid={languageError ? "" : undefined}>
        <label class="pn-field-label" for="language">Language</label>
        <div class="inline">
          <input
            id="language"
            class="pn-input is-mono short"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            placeholder="en"
            bind:value={language}
            disabled={!live}
            aria-describedby="language-hint"
            aria-invalid={languageError ? "true" : undefined}
            oninput={() => {
              languageTouched = true;
              languageError = null;
            }}
          />
          <button
            class="pn-btn pn-btn-primary"
            type="submit"
            disabled={!live || assistant.busy || language.trim() === view.language}
          >
            Save
          </button>
        </div>
        {#if languageError}<span class="pn-field-error" role="alert"><Icon name="alert" />{languageError}</span>{/if}
        <span id="language-hint" class="pn-field-hint">
          A tag such as en, de or en-US. Speech-to-text listens for it and the brain answers in it; the weather is in
          Fahrenheit for en-US. Empty leaves it to the services.
        </span>
      </div>
    </form>

    <form
      class="pn-row is-stack"
      onsubmit={(e) => {
        e.preventDefault();
        void savePlace(place);
      }}
    >
      <div class="pn-field" data-invalid={placeError ? "" : undefined}>
        <label class="pn-field-label" for="place">Place</label>
        {#if view.place}
          <div class="found" id="place-found">
            <span>{view.place.name}</span>
            <span class="coords">{coords(view.place.latitude, view.place.longitude)}</span>
            <button
              class="pn-btn pn-btn-quiet pn-btn-sm"
              type="button"
              disabled={!live || assistant.busy}
              onclick={() => savePlace("")}>Clear</button
            >
          </div>
        {/if}
        <div class="inline">
          <input
            id="place"
            class="pn-input"
            autocomplete="off"
            placeholder={view.place ? "Another town or city" : "A town or city"}
            bind:value={place}
            disabled={!live}
            aria-describedby="place-hint"
            aria-invalid={placeError ? "true" : undefined}
            oninput={() => (placeError = null)}
          />
          <button class="pn-btn pn-btn-primary" type="submit" disabled={!live || assistant.busy || !place.trim()}>
            Find
          </button>
        </div>
        {#if placeError}<span class="pn-field-error" role="alert"><Icon name="alert" />{placeError}</span>{/if}
        <span id="place-hint" class="pn-field-hint">
          For the weather, and so the brain knows where it is. The satellite looks the name up with Open-Meteo and keeps
          the place it found.
        </span>
      </div>
    </form>

    <a class="pn-row" href="#/system">
      <span class="pn-row-text">
        <span class="pn-row-label">Time zone</span>
        <span class="pn-row-hint">The brain gets the local time with each request. Set it under System.</span>
      </span>
      <span class="pn-row-value is-mono">{zone}</span>
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
    {#if placeZone && placeZone !== zone}
      <div class="pn-row">
        <span class="pn-row-text">
          <span class="pn-row-hint">{view.place?.name} is in {placeZone}.</span>
          {#if zoneError}<span class="pn-field-error" role="alert"><Icon name="alert" />{zoneError}</span>{/if}
        </span>
        <button class="pn-btn pn-btn-sm" type="button" disabled={!live} onclick={() => void useZone(placeZone)}
          >Use {placeZone}</button
        >
      </div>
    {/if}
  </Group>

  <Group title="Prompt">
    {#snippet foot()}
      The satellite adds the local time, the place, the language and its name after the prompt, with every request.
    {/snippet}
    <form
      class="pn-row is-stack"
      onsubmit={(e) => {
        e.preventDefault();
        void savePrompt();
      }}
    >
      <div class="pn-field" data-invalid={promptError || tooLong ? "" : undefined}>
        <div class="label-line">
          <label class="pn-field-label" for="prompt">What the brain is told</label>
          <span id="prompt-count" class="count" class:is-over={tooLong}>{promptCount(prompt)}</span>
        </div>
        <textarea
          id="prompt"
          class="pn-input prompt"
          rows="7"
          spellcheck="true"
          bind:value={prompt}
          disabled={!live}
          aria-describedby="prompt-count prompt-hint"
          aria-invalid={promptError || tooLong ? "true" : undefined}
          oninput={() => {
            promptTouched = true;
            promptError = null;
            conflict = false;
            assistant.promptDraft = { text: prompt, base: promptBase };
          }}
        ></textarea>
        {#if promptError}<span class="pn-field-error" role="alert"><Icon name="alert" />{promptError}</span>{/if}
        {#if conflict}
          <div class="conflict">
            <button class="pn-btn pn-btn-sm" type="button" disabled={assistant.busy} onclick={showSaved}>
              Show the saved prompt
            </button>
            <button class="pn-btn pn-btn-sm" type="button" disabled={assistant.busy || tooLong} onclick={saveMineOverIt}>
              Save mine over it
            </button>
          </div>
        {/if}
        <span id="prompt-hint" class="pn-field-hint">
          {#if tooLong}
            Too long to save: at most {PROMPT_MAX.toLocaleString("en")} characters.
          {:else if view.prompt === undefined}
            These are the satellite's voice rules: short, plain spoken answers. Change them as you like.
          {:else if view.prompt === ""}
            Empty: the brain gets only what the satellite adds.
          {:else}
            Your own prompt. Reset brings back the satellite's voice rules.
          {/if}
        </span>
      </div>
      <div class="inline">
        <button
          class="pn-btn pn-btn-primary"
          type="submit"
          disabled={!live || assistant.busy || tooLong || prompt === stored}
        >
          Save
        </button>
        <button
          class="pn-btn"
          type="button"
          disabled={!live || assistant.busy || (view.prompt === undefined && prompt === stored)}
          onclick={() => (view.prompt === undefined ? resetPrompt() : (resetting = true))}
          >Reset to the voice rules</button
        >
      </div>
    </form>
  </Group>
  <Confirm bind:open={resetting} title="Go back to the voice rules?" action="Reset" confirm={resetPrompt}>
    <p>Your own prompt is replaced by the satellite's voice rules. It can't be brought back.</p>
  </Confirm>

  <Group title="Replies">
    <SwitchRow
      id="follow-ups"
      label="Follow-ups"
      checked={view.followUps}
      disabled={!live}
      busy={assistant.busy}
      hint="After each reply the satellite listens for 4 seconds more, without the wake word, so you can answer. Silence ends the conversation."
      toggle={(on) => assistant.update({ followUps: on })}
    />
    <div class="pn-row is-stack">
      <Slider
        label="Pause that ends a request"
        value={view.endOfSpeechPauseMs}
        min={500}
        max={2000}
        step={100}
        format={(ms) => `${(ms / 1000).toFixed(1)} s`}
        disabled={!live}
        hint="How long you can pause before the satellite stops listening. A longer pause gives you time to think, and every reply starts that much later."
        commit={(ms) => assistant.update({ endOfSpeechPauseMs: ms })}
      />
    </div>
    <SwitchRow
      id="keep-conversation"
      label="Continue the conversation when someone else speaks"
      checked={view.keepConversationOnNewSpeaker}
      disabled={!live}
      busy={assistant.busy}
      hint="When the satellite recognizes a different person within 5 minutes, they carry on the same conversation. Off, they start a new one. Needs people enrolled under People."
      toggle={(on) => assistant.update({ keepConversationOnNewSpeaker: on })}
    />
    <SwitchRow
      id="ack"
      label="Acknowledgment"
      checked={!!view.ack?.enabled}
      disabled={!live}
      busy={assistant.busy}
      hint={agent?.handOff
        ? `A short phrase the satellite says when ${presetName(agent.id)} hasn't answered after 3 seconds, so you know it heard you.`
        : "A short phrase the satellite says while a slow brain thinks. Only an agent, such as Hermes or OpenClaw, takes long enough for it."}
      toggle={(on) => saveAck(on, phrase)}
    />
    <form
      class="pn-row is-stack"
      onsubmit={(e) => {
        e.preventDefault();
        void saveAck(!!view.ack?.enabled, phrase);
      }}
    >
      <div class="pn-field" data-invalid={ackError ? "" : undefined}>
        <label class="pn-field-label" for="ack-phrase">Phrase</label>
        <div class="inline">
          <input
            id="ack-phrase"
            class="pn-input"
            autocomplete="off"
            maxlength="100"
            bind:value={phrase}
            disabled={!live}
            aria-describedby="ack-said"
            aria-invalid={ackError ? "true" : undefined}
            oninput={() => {
              phraseTouched = true;
              ackError = null;
            }}
          />
          <button
            class="pn-btn pn-btn-primary"
            type="submit"
            disabled={!live || assistant.busy || phrase.trim() === (view.ack?.phrase ?? "")}
          >
            Save
          </button>
        </div>
        {#if ackError}<span class="pn-field-error" role="alert"><Icon name="alert" />{ackError}</span>{/if}
        <span id="ack-said" class="pn-field-hint">
          {#if view.ackSpoken && view.ackSpoken !== view.ack?.phrase}
            The satellite says “{view.ackSpoken}”, in the conversation's language.
          {:else if view.ackSpoken}
            The satellite says this phrase as it is.
          {/if}
        </span>
      </div>
    </form>
  </Group>

  <Group title="Ask a question">
    <form
      class="pn-row is-stack"
      onsubmit={(e) => {
        e.preventDefault();
        void ask();
      }}
    >
      <div class="pn-field" data-invalid={askError ? "" : undefined}>
        <label class="pn-field-label" for="question">Question</label>
        <div class="inline">
          <input
            id="question"
            class="pn-input"
            autocomplete="off"
            maxlength="1000"
            placeholder="What's the weather tomorrow?"
            bind:value={question}
            disabled={!live || !standalone}
            aria-describedby="question-hint"
            aria-invalid={askError ? "true" : undefined}
            oninput={() => (askError = null)}
          />
          <button
            class="pn-btn pn-btn-primary"
            type="submit"
            disabled={!live || !standalone || assistant.busy || !question.trim()}
          >
            Ask
          </button>
        </div>
        {#if askError}<span class="pn-field-error" role="alert"><Icon name="alert" />{askError}</span>{/if}
        {#if outcome?.failed}
          <span class="pn-field-error" role="alert"><Icon name="alert" />{outcome.text}</span>
        {:else}
          <span class="pn-field-hint" role="status">
            {#if asking && s}{badge(s).word}…{:else if outcome}{outcome.text}{/if}
          </span>
        {/if}
        <span id="question-hint" class="pn-field-hint">
          {#if standalone}
            The brain gets it as if you had said it, and the satellite answers aloud.
          {:else}
            Works in standalone mode. Until then, the checks under Services and Play sample test the services.
          {/if}
        </span>
      </div>
    </form>
  </Group>
{:else if assistant.error}
  <div class="pn-notice" data-tone="danger" role="alert">
    <Icon name="alert" class="pn-icon pn-notice-icon" />
    <div class="pn-notice-body">
      <p class="pn-notice-title">The conversation settings couldn't be read</p>
      <p>{assistant.error}</p>
      <div><button class="pn-btn" type="button" onclick={() => assistant.load()}>Try again</button></div>
    </div>
  </div>
{:else}
  <span class="pn-skeleton" style:height="200px"></span>
  <span class="pn-skeleton" style:height="240px"></span>
{/if}

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .inline {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .inline input {
    flex: 1 1 220px;
    width: auto;
  }
  .inline input.short {
    flex: 0 1 10em;
  }
  .found {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
  }
  .coords {
    font-family: var(--font-mono);
    font-size: 13px;
    color: var(--ink-muted);
  }
  .label-line {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-1) var(--space-3);
  }
  .count {
    font-family: var(--font-mono);
    font-size: 13px;
    line-height: 18px;
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .count.is-over {
    color: var(--danger);
    font-weight: 650;
  }
  .conflict {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .prompt {
    height: auto;
    min-height: 10em;
    padding: var(--space-2) var(--space-3);
    line-height: 22px;
    resize: vertical;
  }
</style>
