<!-- The Overview's reminders (ADR 0047): how many were missed and the next one
     due, from Status. Shown only when there is either. -->
<script lang="ts">
  import { device } from "./device.svelte.ts";
  import Group from "./Group.svelte";
  import Icon from "./Icon.svelte";

  const s = $derived(device.status);
  const zone = $derived(s?.settings?.timeZone || "UTC");
  const next = $derived(s?.nextReminder);
  const when = $derived(
    next
      ? new Date(Number(next.atUnixMs)).toLocaleString(undefined, {
          weekday: "short",
          day: "numeric",
          month: "short",
          hour: "2-digit",
          minute: "2-digit",
          timeZone: zone,
        })
      : "",
  );
</script>

{#if s?.missedReminders || next}
  <Group title="Reminders">
    {#if s?.missedReminders}
      <a class="pn-row" href="#/assistant/reminders">
        <span class="pn-row-text">
          <span class="pn-row-label">{s.missedReminders === 1 ? "1 missed" : `${s.missedReminders} missed`}</span>
          <span class="pn-row-hint is-caution">Waiting for someone to talk to the satellite or press Action</span>
        </span>
        <Icon name="chevron-right" class="pn-icon pn-row-chev" />
      </a>
    {/if}
    {#if next}
      <a class="pn-row" href="#/assistant/reminders">
        <span class="pn-row-text">
          <span class="pn-row-label">{next.alarm ? "Next alarm" : "Next reminder"}</span>
          <span class="pn-row-hint">{when}</span>
        </span>
        <Icon name="chevron-right" class="pn-icon pn-row-chev" />
      </a>
    {/if}
  </Group>
{/if}
