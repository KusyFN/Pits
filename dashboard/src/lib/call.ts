// The call with another member of the satellite group (ADR 0037) in words: the
// Overview's card. No Svelte and no runtime imports beyond view.ts, so
// `node --test` runs it.
import { CALL_STATE, clock } from "./view.ts";

/** The card's heading: who rings, who is called, or who the call is with. */
export function callTitle(c: { state: number; name: string }): string {
  switch (c.state) {
    case CALL_STATE.ended:
      return c.name ? `Call with ${c.name} ended` : "Call to every member ended";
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

/**
 * How long the call has rung or been connected, counting up: `00:42`, `1:04:32` from an
 * hour up. A ring stops after 30 seconds (`RING_TIME` in pinnad's call machine). Nothing
 * once it ended.
 */
export function callElapsed(state: number, sinceMs: number, nowMs: number): string | undefined {
  const time = clock((nowMs - sinceMs) / 1000);
  switch (state) {
    case CALL_STATE.ringing:
    case CALL_STATE.calling:
      return `Ringing for ${time}. It stops after 30 seconds.`;
    case CALL_STATE.connected:
      return `Connected for ${time}.`;
    default:
      return undefined;
  }
}

// pinna.v1.CallEnd and CallRefusal values (TS enums node --test can't load).
const END_REFUSED = 10;
const END_WORDS: Record<number, string> = {
  1: "Someone hung up.",
  2: "The call was declined.",
  3: "Nobody answered within 30 seconds.",
  4: "Another satellite answered first.",
  5: "A satellite in the call turned its microphones off.",
  6: "Nobody spoke on one side.",
  7: "A call lasts at most 10 minutes.",
  8: "The other satellite's sound stopped arriving. Check the Wi-Fi of both satellites.",
  9: "A satellite in the call turned Calls off, or left standalone mode or the satellite group.",
};

/** A member's refusal, in the words the satellite says it. */
function refusalWords(name: string, refusal: number): string {
  switch (refusal) {
    case 1:
      return `${name} has Calls turned off.`;
    case 2:
      return `${name} is muted.`;
    case 3:
      return `${name} is busy.`;
    case 4:
      return `${name} is in Home Assistant mode.`;
    case 5:
      return `${name} has a dashboard password, and this satellite has none.`;
    case 6:
      return `${name} can't be reached.`;
    default:
      return `${name} didn't take the call.`;
  }
}

/** Why the call ended, for the 10 seconds the status keeps it. Nothing before it ends. */
export function callEnd(c: {
  state: number;
  name: string;
  everyone: boolean;
  end: number;
  refusal: number;
}): string | undefined {
  if (c.state !== CALL_STATE.ended) return undefined;
  if (c.end === END_REFUSED) {
    return c.everyone || !c.name ? "Every member refused the call." : refusalWords(c.name, c.refusal);
  }
  return END_WORDS[c.end] ?? "The call ended.";
}
