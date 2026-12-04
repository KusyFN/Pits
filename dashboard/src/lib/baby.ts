// The baby monitor (ADR 0046) in words: this satellite's line, the room a
// satellite plays, which members' rooms can be played, and the Assistant row.
// From Status and AssistantService's group view; no Svelte and no runtime
// imports, so `node --test` runs it.
import { when } from "./view.ts";

// pinna.v1.BabyMonitorMode, BabyMonitorLink and BabyMonitorSensitivity values
// (generated TS enums, which `node --test` cannot load).
export const BABY_MODE = { onNoise: 1, always: 2 } as const;
export const BABY_LINK = { connecting: 1, connected: 2, muted: 3, lost: 4 } as const;
export const BABY_SENSITIVITY = { low: 1, medium: 2, high: 3 } as const;
export type BabySensitivityName = keyof typeof BABY_SENSITIVITY;

/** The "Sensitivity" choice for a pinna.v1.BabyMonitorSensitivity value; medium until set. */
export function sensitivityName(
  value: number | undefined,
): BabySensitivityName {
  return (
    (Object.keys(BABY_SENSITIVITY) as BabySensitivityName[]).find(
      (k) => BABY_SENSITIVITY[k] === value,
    ) ?? "medium"
  );
}

/** This satellite's baby monitor: "Off", or "On since 19:42" in local time. */
export function onText(
  b: { on: boolean; onSinceUnixMs: bigint | number },
  now: Date,
): string {
  if (!b.on) return "Off";
  return `On since ${when(Number(b.onSinceUnixMs), now)}`;
}

/** The line for the room a satellite plays, by how its link to the room is. */
export function playingText(
  p: {
    mac: string;
    name: string;
    link: number;
    linkSinceUnixMs: bigint | number;
  },
  now: Date,
): string {
  const name = p.name || p.mac;
  switch (p.link) {
    case BABY_LINK.connected:
      return `Playing ${name}`;
    case BABY_LINK.muted:
      return `${name}'s microphones are off`;
    case BABY_LINK.lost:
      return `Link to ${name} lost since ${when(Number(p.linkSinceUnixMs), now)}`;
    default:
      // Connecting, and before the first answer.
      return `Connecting to ${name}`;
  }
}

/** The other members whose baby monitor is on: the rooms a satellite can play. */
export function roomsOn<
  T extends { thisSatellite: boolean; babyMonitor?: boolean },
>(members: readonly T[]): T[] {
  return members.filter((m) => !m.thisSatellite && m.babyMonitor === true);
}

/** The Baby monitor row on Assistant: its value and hint, as the Satellite group row has them. */
export function babyMonitorSummary(
  b: { on: boolean; playing?: { name: string; mac: string } } | undefined,
  standalone: boolean,
  // undefined until the group's view is read: nothing is claimed about it yet.
  inGroup: boolean | undefined,
): { value?: string; hint: string } {
  if (!standalone) return { hint: "Needs standalone mode" };
  if (inGroup === undefined)
    return { hint: "A satellite in a child's room that another member plays" };
  if (!inGroup) return { hint: "Needs a satellite group" };
  const playing = b?.playing
    ? `Playing ${b.playing.name || b.playing.mac}`
    : undefined;
  if (!b?.on)
    return {
      value: "Off",
      hint:
        playing ?? "Hold Action for 2 seconds on this satellite to turn it on",
    };
  return { value: "On", hint: playing ?? "Other members can play this room" };
}
