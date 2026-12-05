// The call with another member of the satellite group (ADR 0037) in words: the
// Overview's card. No Svelte and no runtime imports beyond view.ts, so
// `node --test` runs it.
import { CALL_STATE, clock } from "./view.ts";

/** The card's heading: who rings, who is called, or who the call is with. */
export function callTitle(c: { state: number; name: string }): string {
  switch (c.state) {
    case CALL_STATE.ringing:
      return `Call from ${c.name}`;
    case CALL_STATE.calling:
      return c.name ? `Calling ${c.name}` : "Calling every member";
    case CALL_STATE.connected:
      return `In a call with ${c.name}`;
    default:
      return "";
  }
}

/**
 * How to answer, while the satellite rings: there is no Answer button (ADR 0037). The wake
 * word doesn't answer a ring to every member.
 */
export function callHint(c: { state: number; everyone: boolean }): string | undefined {
  if (c.state !== CALL_STATE.ringing) return undefined;
  return c.everyone
    ? "Press Action on this satellite to answer."
    : "Press Action or say the wake word on this satellite to answer.";
}

/** *Decline* while it rings, *Hang up* otherwise. */
export function hangUpLabel(state: number): string {
  return state === CALL_STATE.ringing ? "Decline" : "Hang up";
}

/** How long the call has been in its state, counting up: `00:42`, `1:04:32` from an hour up. */
export function callFor(sinceMs: number, nowMs: number): string {
  return clock((nowMs - sinceMs) / 1000);
}
