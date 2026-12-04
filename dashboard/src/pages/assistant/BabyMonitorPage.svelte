<!-- Assistant › Baby monitor (ADR 0046): this satellite's baby monitor and its
     sensitivity, the room this satellite plays, and the other members whose
     rooms are on. Both roles need standalone mode and a satellite group; a
     satellite in Home Assistant mode can still turn its own off. Read through
     the satellite group, every 30 s while it shows. -->
<script lang="ts">
  import { isStandalone } from "../../lib/assistant.ts";
  import { babyMonitor as baby } from "../../lib/baby.svelte.ts";
  import {
    BABY_LINK,
    BABY_MODE,
    BABY_SENSITIVITY,
    type BabySensitivityName,
    onText,
    playingText,
    roomsOn,
    sensitivityName,
  } from "../../lib/baby.ts";
  import { device } from "../../lib/device.svelte.ts";
  import Group from "../../lib/Group.svelte";
  import { satelliteGroup as group } from "../../lib/group.svelte.ts";
  import Icon from "../../lib/Icon.svelte";
  import Select from "../../lib/Select.svelte";
  import { displayName } from "../../lib/view.ts";

  const s = $derived(device.status);
  const live = $derived(device.link === "live");
  const view = $derived(group.view);
  const standalone = $derived(isStandalone(s));
  const inGroup = $derived(!!view?.on && view.inGroup);
  // Playing a room needs standalone mode and a group; turning off doesn't.
  const ready = $derived(standalone && inGroup);
  const own = $derived(s?.babyMonitor);
  const playing = $derived(own?.playing);
  const others = $derived(roomsOn(view?.members ?? []));
  const now = $derived(new Date(device.now));

  // The room Play plays: the first one on, until the owner picks another.
  let picked = $state("");
  const room = $derived(others.find((m) => m.mac === picked) ?? others[0]);
  let mode = $state<"onNoise" | "always">("onNoise");

  const MODE_CHOICES = [
    { id: "onNoise", label: "On noise" },
    { id: "always", label: "Always" },
  ];
  const SENSITIVITY_CHOICES = [
    { id: "low", label: "Low" },
    { id: "medium", label: "Medium" },
    { id: "high", label: "High" },
  ];

  $effect(() => group.watch());
  // Back after the satellite couldn't be reached: read it again at once.
  let wasLive = device.link === "live";
  $effect(() => {
    if (live && !wasLive) void group.load();
    wasLive = live;
  });

  const refusedFor = (key: string) => (baby.refused?.key === key ? baby.refused.sentence : null);
  // A refusal is about the room and mode it was for, and about this visit.
  $effect(() => () => baby.forget());
  const lost = $derived(playing?.link === BABY_LINK.lost);
  // What the row says while Play waits for the room's first answer.
  const playLine = $derived(
    baby.running === "play" && room
      ? `Connecting to ${room.name || room.mac}`
      : playing
        ? playingText(playing, now)
        : "Not playing a room.",
  );
</script>

{#if s && view}
  {#if !standalone}
    <Group title="Baby monitor">
      <div class="pn-row">
        <span class="pn-row-hint" role="status">
          The baby monitor needs standalone mode. To switch, choose Standalone under Runs requests with on the
          <a href="#/assistant">Assistant</a> page.
        </span>
      </div>
    </Group>
  {:else if !inGroup}
    <Group title="Baby monitor">
      <div class="pn-row">
        <span class="pn-row-hint" role="status">
          The baby monitor needs a satellite group. Turn on <a href="#/assistant/group">Satellite group</a> and add this
          satellite and the satellite in the room to it.
        </span>
      </div>
    </Group>
  {/if}

  <Group title="This satellite">
    {#snippet foot()}
      Holding Action on this satellite turns its baby monitor on and off. Nothing else turns it on.
    {/snippet}
    <div class="pn-row">
      <div class="pn-row-text">
        <span class="pn-row-label">{onText(own ?? { on: false, onSinceUnixMs: 0 }, now)}</span>
        {#if own?.on}
          <span class="pn-row-hint">
            {own.playedBy.length ? `Played by ${own.playedBy.join(", ")}` : "No other member plays this room."}
          </span>
        {:else if ready}
          <span class="pn-row-hint">Hold Action for 2 seconds to turn it on.</span>
        {/if}
        {#if refusedFor("off")}
          <span class="pn-field-error" role="alert"><Icon name="alert" />{refusedFor("off")}</span>
        {/if}
      </div>
      {#if own?.on}
        <button
          class="pn-btn"
          type="button"
          disabled={!live || !!baby.running}
          onclick={() => baby.turnOff("", displayName(s))}>Turn off</button
        >
      {/if}
    </div>
    <Select
      id="baby-sensitivity"
      label="Sensitivity"
      hint="How much louder than the room's quietest moment a sound must be before the baby monitor sends it."
      value={sensitivityName(s.settings?.babyMonitorSensitivity)}
      options={SENSITIVITY_CHOICES}
      disabled={!live}
      choose={(id) => device.updateSettings({ babyMonitorSensitivity: BABY_SENSITIVITY[id as BabySensitivityName] })}
    />
  </Group>

  {#if ready}
    <Group title="Play a room">
      {#snippet foot()}
        A room plays at this satellite's volume. Playing one replaces the room it plays now. At volume 0 it refuses.
      {/snippet}
      {#if room}
        <Select
          id="baby-room"
          label="Room"
          hint="Only members whose baby monitor is on are listed. To turn one on, hold Action for 2 seconds on the satellite in that room."
          value={room.mac}
          options={others.map((m) => ({ id: m.mac, label: m.name || m.mac }))}
          disabled={!live || !!baby.running}
          choose={(id) => {
            picked = id;
            baby.forget();
          }}
        />
        <Select
          id="baby-mode"
          label="Mode"
          hint="On noise sends audio only while the room is loud. Always sends it for as long as this satellite plays the room."
          value={mode}
          options={MODE_CHOICES}
          disabled={!live || !!baby.running}
          choose={(id) => {
            mode = id as "onNoise" | "always";
            baby.forget();
          }}
        />
      {:else}
        <div class="pn-row">
          <span class="pn-row-hint">
            No other member's baby monitor is on, so there is no room to play. To turn one on, hold Action for 2 seconds
            on the satellite in that room.
          </span>
        </div>
      {/if}
      <!-- The room it plays stays here with Stop even when the room no longer
           counts as on, such as while the link is lost. -->
      {#if room || playing}
        <div class="pn-row">
          <div class="pn-row-text">
            <span class="pn-row-label" class:lost role="status">
              {#if lost}<Icon name="alert" />{/if}{playLine}
            </span>
            {#if lost}
              <span class="pn-row-hint">
                This satellite sounds an alarm every 2 minutes until the room answers. Check that the satellite in the
                room is on and has Wi-Fi.
              </span>
            {:else if room && s.volume === 0}
              <span class="pn-row-hint">The volume is 0. Turn it up, or Play refuses.</span>
            {/if}
            {#if refusedFor("play")}
              <span class="pn-field-error" role="alert"><Icon name="alert" />{refusedFor("play")}</span>
            {/if}
            {#if refusedFor("stop")}
              <span class="pn-field-error" role="alert"><Icon name="alert" />{refusedFor("stop")}</span>
            {/if}
          </div>
          <div class="actions">
            {#if playing}
              <button
                class="pn-btn pn-btn-quiet"
                type="button"
                disabled={!live || !!baby.running}
                onclick={() => baby.stop(playing.name || playing.mac)}>Stop</button
              >
            {/if}
            {#if room}
              <button
                class="pn-btn"
                type="button"
                disabled={!live || !!baby.running}
                onclick={() => baby.play(room.mac, room.name || room.mac, BABY_MODE[mode])}>Play</button
              >
            {/if}
          </div>
        </div>
      {/if}
    </Group>
  {/if}

  {#if inGroup}
    <Group title="Other members">
      {#snippet foot()}
        Turning off a member's baby monitor stops every member that plays its room, without an alarm.
      {/snippet}
      {#each others as m (m.mac)}
        {@const key = `off:${m.mac}`}
        <div class="pn-row">
          <div class="pn-row-text">
            <span class="pn-row-label">{m.name || m.mac}</span>
            <span class="pn-row-hint">On. Other members can play this room.</span>
            {#if refusedFor(key)}
              <span class="pn-field-error" role="alert"><Icon name="alert" />{refusedFor(key)}</span>
            {/if}
          </div>
          <button
            class="pn-btn pn-btn-quiet pn-btn-sm"
            type="button"
            disabled={!live || !!baby.running}
            aria-label={`Turn off the baby monitor on ${m.name || m.mac}`}
            onclick={() => baby.turnOff(m.mac, m.name || m.mac)}>Turn off</button
          >
        </div>
      {:else}
        <div class="pn-row">
          <span class="pn-row-hint">No other member's baby monitor is on.</span>
        </div>
      {/each}
    </Group>
  {/if}
{:else if group.error}
  <div class="pn-notice" data-tone="danger" role="alert">
    <Icon name="alert" class="pn-icon pn-notice-icon" />
    <div class="pn-notice-body">
      <p class="pn-notice-title">The satellite group couldn't be read</p>
      <p>{group.error}</p>
      <div><button class="pn-btn" type="button" onclick={() => group.load()}>Try again</button></div>
    </div>
  </div>
{:else}
  <span class="pn-skeleton" style:height="72px" aria-hidden="true"></span>
{/if}

<style>
  /* Stop and Play side by side; on a narrow row, one under the other. */
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  /* A lost link is the one state here that is an alarm: in the danger colour,
     with the field error's icon. */
  .lost {
    color: var(--danger);
    display: flex;
    align-items: flex-start;
    gap: 6px;
  }
  .lost :global(.pn-icon) {
    width: 14px;
    height: 14px;
    margin-top: 3px;
    stroke-width: 2;
  }
</style>
