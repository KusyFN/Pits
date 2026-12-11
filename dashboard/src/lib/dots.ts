// ChatGPT Dots (ADR 0050): the words the page shows for the link, the call and
// the last error, and the choices for the wake word. No calls here, so that
// the tests reach it.
import type { DotsError, DotsStatus } from "../gen/pinna/v1/dots_pb.ts";

// The values of pinna.v1.DotsLink, DotsCallPhase and DotsErrorKind. The
// generated enums are TypeScript enums, which the unit tests' Node can't load.
export const DOTS_LINK = { off: 1, connecting: 2, connected: 3, waiting: 4 } as const;
export const DOTS_PHASE = { idle: 1, connecting: 2, listening: 3, speaking: 4 } as const;
export const DOTS_ERROR = { loginNeeded: 1, unreachable: 2, tokenRejected: 3, bridge: 4, settings: 5, incompatible: 6 } as const;

/** The wake word value that routes every active wake word. */
export const EVERY_WAKE_WORD = "*";

/** The limits `SetDots` accepts, in seconds. */
export const LIMITS = {
  idle: { min: 15, max: 600 },
  maxCall: { min: 60, max: 7200 },
  reconnectMax: { min: 5, max: 600 },
} as const;

function clock(ms: bigint | number, now: Date): string {
  const at = new Date(Number(ms));
  const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  return at.toDateString() === now.toDateString() ? time : `${at.toLocaleDateString()} ${time}`;
}

/** The link's line, such as "Connected to chatgpt-dot-call". */
export function linkText(s: DotsStatus | undefined): string {
  if (!s) return "Off";
  switch (s.link as number) {
    case DOTS_LINK.connected:
      return s.backend ? `Connected to ${s.backend}` : "Connected";
    case DOTS_LINK.connecting:
      return "Connecting to the bridge";
    case DOTS_LINK.waiting:
      return s.retryInS > 0 ? `Not connected. Next attempt in ${s.retryInS} s.` : "Not connected.";
    default:
      return "Off";
  }
}

/** The call's line, in the phase words the dashboard uses. */
export function phaseText(s: DotsStatus | undefined, now: Date): string {
  if (!s) return "No call";
  switch (s.phase as number) {
    case DOTS_PHASE.connecting:
      return "Opening a call";
    case DOTS_PHASE.listening:
      return s.callSinceMs ? `Listening, in a call since ${clock(s.callSinceMs, now)}` : "Listening";
    case DOTS_PHASE.speaking:
      return s.callSinceMs ? `Speaking, in a call since ${clock(s.callSinceMs, now)}` : "Speaking";
    default:
      return "No call";
  }
}

export function inCall(s: DotsStatus | undefined): boolean {
  const p = s?.phase as number | undefined;
  return p === DOTS_PHASE.connecting || p === DOTS_PHASE.listening || p === DOTS_PHASE.speaking;
}

export function lastConnectedText(s: DotsStatus | undefined, now: Date): string {
  return s?.lastConnectedMs ? `Last connected at ${clock(s.lastConnectedMs, now)}` : "Not connected since the satellite started";
}

/** What to do about an error, after its own sentence. */
export function errorAdvice(e: DotsError): string {
  switch (e.kind as number) {
    case DOTS_ERROR.loginNeeded:
      return "Sign in to ChatGPT again on the bridge's computer: run dotdot login there, then try a call.";
    case DOTS_ERROR.tokenRejected:
      return "Copy DOTDOT_TOKEN from the bridge's .env file into Token.";
    case DOTS_ERROR.unreachable:
      return "Check that the bridge runs (systemctl --user status dotdot-bridge) and that the address is right.";
    case DOTS_ERROR.incompatible:
      return "Update dotdot on the bridge's computer, or set its [pipewire] audio back to 16000 Hz, 1 channel, 20 ms frames.";
    case DOTS_ERROR.settings:
      return "Change the address: use wss://, or an address on your LAN or Tailscale network.";
    default:
      return "See the bridge's log for the details (journalctl --user -u dotdot-bridge).";
  }
}

export function errorText(e: DotsError | undefined, now: Date): string | null {
  if (!e) return null;
  const when = e.atMs ? ` (${clock(e.atMs, now)})` : "";
  return `${e.message}${when}`;
}

/** The wake word choices: none, every active word, and each active word by its phrase. */
export function wakeWordChoices(
  active: string[],
  available: { id: string; phrase: string }[],
  current: string,
): { id: string; label: string }[] {
  const phrase = (id: string) => available.find((w) => w.id === id)?.phrase ?? id;
  const choices = [
    { id: "", label: "None" },
    { id: EVERY_WAKE_WORD, label: "Every wake word" },
    ...active.map((id) => ({ id, label: phrase(id) })),
  ];
  // A saved word that is no longer active still shows, so that it isn't lost silently.
  if (current && !choices.some((c) => c.id === current)) {
    choices.push({ id: current, label: `${phrase(current)} (not active)` });
  }
  return choices;
}

/** Whether a number of seconds is inside a limit. */
export function inRange(v: number, limit: { min: number; max: number }): boolean {
  return Number.isInteger(v) && v >= limit.min && v <= limit.max;
}

/** A bridge address the satellite accepts: ws:// or wss://, with a host. */
export function addressProblem(url: string): string | null {
  const trimmed = url.trim();
  if (!trimmed) return "Enter the bridge's address.";
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return "Enter an address such as ws://100.64.0.5:8765/ws.";
  }
  if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") return "The address must start with ws:// or wss://.";
  if (!parsed.hostname) return "The address needs a host name or address.";
  if (parsed.username || parsed.password) return "Enter the token in its own field, not in the address.";
  if (parsed.protocol === "ws:" && isPublicIpv4(parsed.hostname))
    return "ws:// sends the token unencrypted. Use wss://, or an address on your LAN or Tailscale network.";
  return null;
}

/**
 * Whether `host` is an IPv4 address outside the ranges the satellite allows
 * for ws:// (crates/pinna-dots/src/endpoint.rs): loopback, RFC 1918,
 * link-local and 100.64.0.0/10, which Tailscale uses. A host name or an IPv6
 * address is left to the satellite, which checks every address it resolves.
 */
function isPublicIpv4(host: string): boolean {
  const parts = host.split(".");
  if (parts.length !== 4 || !parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255)) return false;
  const [a, b] = parts.map(Number) as [number, number];
  const local =
    a === 127 ||
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 169 && b === 254) ||
    (a === 100 && b >= 64 && b <= 127);
  return !local;
}
