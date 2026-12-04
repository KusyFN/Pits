<script lang="ts">
  import { create } from "@bufbuild/protobuf";
  import { onMount, tick } from "svelte";

  import { ActionGestureSchema, WakeWordIdsSchema } from "../gen/pinna/v1/device_pb.ts";
  import { device } from "../lib/device.svelte.ts";
  import { chars, isStandalone } from "../lib/assistant.ts";
  import Group from "../lib/Group.svelte";
  import Icon from "../lib/Icon.svelte";
  import Select from "../lib/Select.svelte";
  import Slider from "../lib/Slider.svelte";
  import SwitchRow from "../lib/SwitchRow.svelte";
  import { people } from "../lib/people.svelte.ts";
  import {
    type ActionGestureName,
    ALARM_SOUND,
    type AlarmSoundName,
    alarmSoundName,
    BUTTON_ACTION,
    type ButtonActionName,
    buttonActionHint,
    buttonActionName,
    buttonActionOptions,
    micHint,
    WAKE_TONE,
    type WakeToneName,
    wakeHint,
    wakeToneName,
    wakeWordsHint,
  } from "../lib/view.ts";

  const s = $derived(device.status);
  // The People row shows how many people there are; it stays blank until they are read.
  onMount(() => void people.load());
  const set = $derived(s?.settings);
  const live = $derived(device.link === "live");

  // Two words at most, chosen in Home Assistant while it is connected in
  // Home Assistant mode, here otherwise (ADR 0013, ADR 0017). `first`/`second`
  // are positions in the active list.
  const words = $derived(s?.wakeWord?.available ?? []);
  const chosen = $derived(set?.wakeWords ?? []);
  const first = $derived(chosen[0] ?? "");
  const second = $derived(chosen[1] ?? "");
  const standalone = $derived(isStandalone(s));
  const locked = $derived(!live || (!!s?.haConnected && !standalone) || words.length === 0);
  const WAKE_TONE_CHOICES = [
    { id: "soft", label: "Soft" },
    { id: "low", label: "Low" },
    { id: "classic", label: "Classic" },
  ];
  const ALARM_CHOICES = [
    { id: "beeps", label: "Beeps" },
    { id: "chimes", label: "Chimes" },
    { id: "bell", label: "Bell" },
  ];
  // The Action button (ADR 0048). A question's draft is what the owner typed,
  // null while the field follows the satellite; `asking` shows the field for a
  // Prompt that has no question saved yet.
  const GESTURE_FIELD = { press: "actionPress", doublePress: "actionDoublePress", hold: "actionHold" } as const;
  const gestureAction = (g: ActionGestureName) => buttonActionName(set?.[GESTURE_FIELD[g]]?.action, g);
  // While the first question is typed, the select already shows the choice.
  const shownAction = (g: ActionGestureName) => (questions[g].asking ? "prompt" : gestureAction(g));
  const savedQuestion = (g: ActionGestureName) => set?.[GESTURE_FIELD[g]]?.prompt ?? "";
  const questionOf = (g: ActionGestureName) => (questions[g].draft ?? savedQuestion(g)).trim();
  let questions = $state<Record<ActionGestureName, { draft: string | null; asking: boolean; error: string | null }>>({
    press: { draft: null, asking: false, error: null },
    doublePress: { draft: null, asking: false, error: null },
    hold: { draft: null, asking: false, error: null },
  });
  const lockHint = $derived(s ? wakeWordsHint(s) : undefined);
  const asOptions = (except: string) =>
    words.filter((w) => w.id !== except).map((w) => ({ id: w.id, label: w.phrase }));
  // The first list names the empty state; the second offers "None" outright.
  const firstOptions = $derived([
    ...(chosen.length === 0 ? [{ id: "", label: "No wake word" }] : []),
    ...asOptions(second),
  ]);
  const secondOptions = $derived([{ id: "", label: "None" }, ...asOptions(first)]);

  function chooseWords(which: "first" | "second", id: string) {
    const ids = (which === "first" ? [id, second] : [first, id]).filter(Boolean);
    return device.updateSettings({ wakeWords: create(WakeWordIdsSchema, { ids }) });
  }

  function gestureSettings(g: ActionGestureName, action: number, prompt: string) {
    const gesture = create(ActionGestureSchema, { action, prompt });
    return g === "press"
      ? { actionPress: gesture }
      : g === "doublePress"
        ? { actionDoublePress: gesture }
        : { actionHold: gesture };
  }

  // Ask a question with none saved only shows the field; the action is sent on Save.
  function chooseAction(g: ActionGestureName, id: string) {
    const action = BUTTON_ACTION[id as ButtonActionName];
    questions[g].asking = action === BUTTON_ACTION.prompt && !savedQuestion(g);
    if (questions[g].asking) {
      // The field to fill in appears under the row: go there.
      void tick().then(() => document.getElementById(`action-question-${g}`)?.focus());
      return;
    }
    return device.updateSettings(gestureSettings(g, action, ""));
  }

  async function saveQuestion(g: ActionGestureName) {
    const q = questions[g];
    q.error = await device.saveSettings(gestureSettings(g, BUTTON_ACTION.prompt, questionOf(g)));
    if (!q.error) {
      q.draft = null;
      q.asking = false;
    }
  }
</script>

{#snippet questionField(g: ActionGestureName)}
  <form
    class="pn-row is-stack"
    onsubmit={(e) => {
      e.preventDefault();
      void saveQuestion(g);
    }}
  >
    <div class="pn-field" data-invalid={questions[g].error ? "" : undefined}>
      <label class="pn-field-label" for="action-question-{g}">Question</label>
      <div class="inline">
        <input
          id="action-question-{g}"
          class="pn-input"
          autocomplete="off"
          spellcheck="false"
          placeholder="What's on my calendar today?"
          value={questions[g].draft ?? savedQuestion(g)}
          disabled={!live}
          aria-describedby="action-question-{g}-hint"
          aria-invalid={questions[g].error || chars(questionOf(g)) > 1000 ? "true" : undefined}
          oninput={(e) => {
            questions[g].draft = e.currentTarget.value;
            questions[g].error = null;
          }}
        />
        <button
          class="pn-btn pn-btn-primary"
          type="submit"
          disabled={!live ||
            device.busy ||
            !questionOf(g) ||
            questionOf(g) === savedQuestion(g) ||
            chars(questionOf(g)) > 1000}
        >
          Save
        </button>
      </div>
      {#if questions[g].error}<span class="pn-field-error" role="alert"><Icon name="alert" />{questions[g].error}</span>
      {:else if chars(questionOf(g)) > 1000}<span class="pn-field-error" role="alert"
          ><Icon name="alert" />A question is at most 1,000 characters.</span
        >{/if}
      <span id="action-question-{g}-hint" class="pn-field-hint">
        In standalone mode, the satellite asks it without listening first and speaks the reply.
      </span>
    </div>
  </form>
{/snippet}

{#if s && set}
  <Group title="Wake word">
    <SwitchRow
      id="wake"
      label="Wake word"
      checked={set.wakeWord}
      disabled={!live}
      busy={device.busy}
      hint={wakeHint(s)}
      toggle={(on) => device.updateSettings({ wakeWord: on })}
    />
    <Select
      id="wake-word"
      label="Wake word"
      value={first}
      options={firstOptions}
      hint={lockHint}
      disabled={locked}
      choose={(id) => chooseWords("first", id)}
    />
    <Select
      id="wake-word-2"
      label="Second wake word"
      value={second}
      options={secondOptions}
      hint={lockHint ?? 'Optional. "None" leaves just the word above.'}
      disabled={locked}
      choose={(id) => chooseWords("second", id)}
    />
    <a class="pn-row" href="#/voice/wake-words">
      <span class="pn-row-text">
        <span class="pn-row-label">Wake words</span>
        <span class="pn-row-hint">Add your own wake word, or remove one</span>
      </span>
      <span class="pn-row-value is-mono">{words.length}</span>
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
    <a class="pn-row" href="#/voice/people">
      <span class="pn-row-text">
        <span class="pn-row-label">People</span>
        <span class="pn-row-hint">Recognize who speaks, and give each person their own instructions</span>
      </span>
      <span class="pn-row-value is-mono">{people.view ? people.view.people.length : ""}</span>
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
    <a class="pn-row" href="#/voice/wake-word">
      <span class="pn-row-text">
        <span class="pn-row-label">Sensitivity</span>
        <span class="pn-row-hint">How easily it wakes, its recent wakes, and tuning it from the satellite's buttons</span>
      </span>
      <span class="pn-row-value is-mono">{set.wakeSensitivity}</span>
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
  </Group>

  <Group title="Microphones">
    <SwitchRow
      id="mics"
      label="Microphones"
      checked={!s.muted}
      disabled={!live || s.hardwareMuted}
      busy={device.busy}
      hint={micHint(s) ?? "The microphone button on the satellite turns them off too."}
      toggle={(on) => device.setMicrophones(on)}
    />
  </Group>

  <Group title="Sound">
    <div class="pn-row is-stack">
      <Slider
        label="Volume"
        value={s.volume}
        disabled={!live}
        hint="Everything the satellite plays: music, chimes and replies."
        commit={(v) => device.setVolume(v)}
      />
    </div>
    <SwitchRow
      id="reply-follows"
      label="Replies follow Volume"
      checked={set.replyVolume === undefined}
      disabled={!live}
      busy={device.busy}
      hint="Off: replies and announcements get their own volume."
      toggle={(on) => device.updateSettings({ replyFollowsVolume: on })}
    />
    {#if set.replyVolume !== undefined}
      <div class="pn-row is-stack">
        <Slider
          label="Reply volume"
          value={set.replyVolume}
          disabled={!live}
          hint={set.replyVolume > s.volume
            ? `Replies, announcements and timer alarms play at ${s.volume} now: never louder than Volume.`
            : "Replies, announcements and timer alarms. They are never louder than Volume."}
          commit={(v) => device.updateSettings({ replyVolume: v })}
        />
      </div>
    {/if}
    <SwitchRow
      id="wake-sound"
      label="Wake sound"
      checked={set.wakeSound}
      disabled={!live}
      busy={device.busy}
      hint="A short chime when it starts listening."
      toggle={(on) => device.updateSettings({ wakeSound: on })}
    />
    <Select
      id="wake-sound-tone"
      label="Wake sound tone"
      hint="Plays once when you choose it."
      value={wakeToneName(set.wakeSoundTone)}
      options={WAKE_TONE_CHOICES}
      disabled={!live}
      choose={(id) => device.updateSettings({ wakeSoundTone: WAKE_TONE[id as WakeToneName] })}
    />
    <Select
      id="timer-alarm-sound"
      label="Timer alarm sound"
      hint="Plays once when you choose it."
      value={alarmSoundName(set.timerAlarmSound)}
      options={ALARM_CHOICES}
      disabled={!live}
      choose={(id) => device.updateSettings({ timerAlarmSound: ALARM_SOUND[id as AlarmSoundName] })}
    />
    <a class="pn-row" href="#/voice/media-sources">
      <span class="pn-row-text">
        <span class="pn-row-label">Media sources</span>
        <span class="pn-row-hint">Let phones, computers and Music Assistant play music on this satellite, or play a URL</span>
      </span>
      <span class="pn-row-value"
        >{[set.airplay && "AirPlay", set.bluetooth && "Bluetooth", set.sendspin && "Sendspin"]
          .filter(Boolean)
          .join(", ") || "Off"}</span
      >
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
  </Group>

  <Group title="Action button">
    <Select
      id="action-press"
      label="Press"
      hint={buttonActionHint("press", shownAction("press"), standalone)}
      value={shownAction("press")}
      options={buttonActionOptions("press", standalone, shownAction("press"))}
      disabled={!live}
      choose={(id) => chooseAction("press", id)}
    />
    {#if shownAction("press") === "prompt"}
      {@render questionField("press")}
    {/if}
    <Select
      id="action-double-press"
      label="Double press"
      hint={buttonActionHint("doublePress", shownAction("doublePress"), standalone)}
      value={shownAction("doublePress")}
      options={buttonActionOptions("doublePress", standalone, shownAction("doublePress"))}
      disabled={!live}
      choose={(id) => chooseAction("doublePress", id)}
    />
    {#if shownAction("doublePress") === "prompt"}
      {@render questionField("doublePress")}
    {/if}
    <Select
      id="action-hold"
      label="Hold"
      hint={buttonActionHint("hold", shownAction("hold"), standalone)}
      value={shownAction("hold")}
      options={buttonActionOptions("hold", standalone, shownAction("hold"))}
      disabled={!live}
      choose={(id) => chooseAction("hold", id)}
    />
    {#if shownAction("hold") === "prompt"}
      {@render questionField("hold")}
    {/if}
  </Group>

  <Group title="Ring">
    <a class="pn-row" href="#/voice/ring">
      <span class="pn-row-text">
        <span class="pn-row-label">Ring</span>
        <span class="pn-row-hint">Its brightness, the listening direction, the ring as a light, and what each state looks like</span>
      </span>
      <span class="pn-row-value is-mono">{set.ledBrightness}</span>
      <Icon name="chevron-right" class="pn-icon pn-row-chev" />
    </a>
  </Group>

  <p class="pn-group-foot">
    These settings are shared with Home Assistant: a change here shows up there, and the other way round. The
    satellite keeps them across restarts.
  </p>
{/if}

