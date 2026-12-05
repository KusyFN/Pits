// Standalone mode in words (ADR 0017): the mode, the three slots and what
// stops standalone from running. From Status and AssistantService's view; no
// Svelte and no runtime imports, so `node --test` runs it.
import type {
  Assistant,
  DeviceTool,
  McpServerCredential,
  Preset,
  ProviderConnection,
} from "../gen/pinna/v1/assistant_pb.ts";
import type { AssistantStatus, Status } from "../gen/pinna/v1/device_pb.ts";
import type { Tone } from "./view.ts";

// pinna.v1.Mode values (a generated TS enum, which `node --test` cannot load).
export const MODE = { homeAssistant: 0, standalone: 1 } as const;

/** The satellite answers requests itself. */
export function isStandalone(s: Pick<Status, "mode"> | null | undefined): boolean {
  return s?.mode === MODE.standalone;
}

export type SlotKey = "stt" | "brain" | "tts";

/** The slots of a standalone request, in the order a request uses them. */
export const SLOTS: readonly { key: SlotKey; name: string; holds: "model" | "voice" }[] = [
  { key: "stt", name: "Speech-to-text", holds: "model" },
  { key: "brain", name: "Brain", holds: "model" },
  { key: "tts", name: "Text-to-speech", holds: "voice" },
];

const PRESET_NAMES: Record<string, string> = {
  openai: "OpenAI",
  openrouter: "OpenRouter",
  anthropic: "Anthropic",
  gemini: "Google Gemini",
  groq: "Groq",
  mistral: "Mistral",
  elevenlabs: "ElevenLabs",
  ollama: "Ollama",
  lmstudio: "LM Studio",
  hermes: "Hermes",
  openclaw: "OpenClaw",
  custom: "Other server",
};

/** A preset as people know the service; an id this page doesn't know as it is. */
export function presetName(id: string): string {
  return PRESET_NAMES[id] ?? id;
}

/** `gpt-4o-mini via OpenAI`; the service alone when it chooses the model itself. */
export function slotName(model: string, preset: string): string {
  return model ? `${model} via ${presetName(preset)}` : presetName(preset);
}

/**
 * Status's brain label ("openai: gpt-4o-mini", as pinnad builds it) as the
 * page says it: "gpt-4o-mini via OpenAI". Another shape is shown as it is.
 */
export function brainLabel(label: string): string {
  const at = label.indexOf(": ");
  if (at < 0) return label;
  return slotName(label.slice(at + 2), label.slice(0, at));
}

export type SlotLine = {
  key: SlotKey;
  name: string;
  ready: boolean;
  /** The state in a word or two, for a pn-health. */
  word: string;
  tone: Tone;
  /** What it runs on, or what to do about it. */
  detail: string;
};

/**
 * Each slot's state for the checklist that gates standalone mode. Readiness
 * comes from Status, which follows every change; the view adds what each slot
 * runs on. `failed` holds the sentence of a check that failed on this page.
 */
export function slotLines(
  status: AssistantStatus | undefined,
  view: Assistant | null,
  failed: Partial<Record<SlotKey, string>> = {},
): SlotLine[] {
  const live = status ? { stt: status.sttReady, brain: status.brainReady, tts: status.ttsReady } : null;
  return SLOTS.map(({ key, name, holds }) => {
    const choice = view?.[key];
    const ready = live ? live[key] : !!choice?.ready;
    const connection = view?.connections.find((c) => c.id === choice?.connection);
    const runsOn = choice && connection ? slotName(choice.model, connection.preset) : "";
    if (ready) return { key, name, ready, word: "Ready", tone: "ok", detail: runsOn || "Passed its check." };
    const why = failed[key];
    if (why) return { key, name, ready, word: "Check failed", tone: "danger", detail: why };
    if (choice)
      return {
        key,
        name,
        ready,
        word: "Not checked",
        tone: "caution",
        detail: `${runsOn ? `${runsOn}: its` : "Its"} connection changed since the last check. Check it again.`,
      };
    return { key, name, ready, word: "Not set up", tone: "caution", detail: `Choose a connection and a ${holds}.` };
  });
}

type Failure = Pick<AssistantStatus, "lastError" | "lastErrorSlot" | "lastErrorPreset" | "lastErrorUnixMs">;

/** The slot the last failed request failed in; `null` without one. */
export function errorSlot(a: Failure | undefined): SlotKey | "tool" | null {
  if (!a?.lastError) return null;
  return (["stt", "brain", "tts", "tool"] as const).find((k) => k === a.lastErrorSlot) ?? null;
}

const FAILED_PART: Record<string, string> = {
  stt: "Speech-to-text",
  brain: "The brain",
  tts: "Text-to-speech",
  tool: "A tool",
};

/**
 * The last failed request as the owner reads it: what failed, through which
 * service, when, and the satellite's sentence for why. Empty without one.
 */
export function failureText(a: Failure | undefined, timeZone?: string): string {
  if (!a?.lastError) return "";
  const part = FAILED_PART[a.lastErrorSlot] ?? "A request";
  const service = a.lastErrorPreset ? ` (${presetName(a.lastErrorPreset)})` : "";
  const ms = Number(a.lastErrorUnixMs);
  const at = ms
    ? ` at ${new Date(ms).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", timeZone })}`
    : "";
  return `${part}${service} failed${at}. ${a.lastError}`;
}

/** What an MCP server's name becomes: lowercase, words joined by hyphens. */
export function mcpName(typed: string): string {
  return typed
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 24)
    .replace(/-+$/, "");
}

/**
 * Whether an owner's MCP tool is on: its switch, else on. A server that
 * listed more than 32 tools when it was added got a switch, off, for each
 * (ADR 0017), so this needs no count.
 */
export function mcpToolOn(tools: Record<string, boolean>, name: string): boolean {
  return tools[name] ?? true;
}

/** How an MCP server answered when last asked for its tools, and how many are on. */
export function mcpStatus(
  s: { enabled: boolean; tools: number; problem: string; listed: { name: string }[] },
  switches: Record<string, boolean>,
): { text: string; failed: boolean } {
  if (!s.enabled) return { text: "Off", failed: false };
  if (s.problem) return { text: s.problem, failed: true };
  if (s.tools) {
    const on = s.listed.filter((t) => mcpToolOn(switches, t.name)).length;
    return { text: `${on} of ${s.tools} ${s.tools === 1 ? "tool" : "tools"} on`, failed: false };
  }
  return { text: "Not asked yet", failed: false };
}

/** The most tools the brain takes in one request (ADR 0017). */
export const BRAIN_TOOLS = 64;
/** A server that lists more tools than this is added with them off (ADR 0017). */
export const MANY_TOOLS = 32;

/**
 * One of Pinna's tools the brain is offered as a function. The web search
 * switch is never one (ADR 0017): the brain's service searches.
 */
function offeredToBrain(tools: Record<string, boolean>, t: Pick<DeviceTool, "name" | "offByDefault" | "brain">) {
  return t.brain && t.name !== "web_search" && toolOn(tools, t);
}

/**
 * How many tools the brain is offered with the switches as they are:
 * Pinna's own that it takes, then those of the MCP servers that are on. The
 * tools for a satellite group count outside one too, so it can say two
 * more than the brain gets.
 */
export function brainToolsOn(view: {
  deviceTools: Pick<DeviceTool, "name" | "offByDefault" | "brain">[];
  tools: Record<string, boolean>;
  mcpServers: { enabled: boolean; listed: { name: string }[] }[];
}): number {
  const own = view.deviceTools.filter((t) => offeredToBrain(view.tools, t)).length;
  const servers = view.mcpServers
    .filter((s) => s.enabled)
    .flatMap((s) => s.listed)
    .filter((t) => mcpToolOn(view.tools, t.name)).length;
  return own + servers;
}

/** A server as the page shows it: its host and port, never a path or query. */
export function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}

/** A stored key: set, with its last four characters, which tell keys apart. */
export function keyShown(c: Pick<ProviderConnection, "keySet" | "keyLast4">): string {
  return c.keySet ? `key ••••${c.keyLast4}` : "no key";
}

/**
 * A connection's address as the page shows it: a hosted service's host, or
 * the whole address of a server the owner named, path included, so a
 * missing /v1 can be seen.
 */
export function connectionAddress(c: Pick<ProviderConnection, "preset" | "baseUrl">, presets: Preset[]): string {
  const preset = presets.find((p) => p.id === c.preset);
  return addressKind(preset?.baseUrl ?? "") === "fixed" ? hostOf(c.baseUrl) : c.baseUrl;
}

/**
 * What a preset's address asks the owner for: nothing (a hosted service),
 * the computer a local server runs on, that and its port, or the whole
 * address. Follows the placeholders in the preset's address.
 */
export type AddressKind = "fixed" | "host" | "host-port" | "url";

export function addressKind(presetUrl: string): AddressKind {
  if (!presetUrl) return "url";
  if (presetUrl.includes("<host>:<port>")) return "host-port";
  if (presetUrl.includes("<host>")) return "host";
  return "fixed";
}

type Serves = Pick<Preset, "stt" | "brain" | "tts">;

export function servesSlot(p: Serves, key: SlotKey): boolean {
  return key === "stt" ? p.stt : key === "brain" ? p.brain : p.tts;
}

/** "a, b and c" */
function list(words: string[]): string {
  return words.length > 1 ? `${words.slice(0, -1).join(", ")} and ${words.at(-1)}` : (words[0] ?? "");
}

/** The slots a preset can serve, as a sentence's start: "Speech-to-text and text-to-speech". */
export function servesWords(p: Serves): string {
  const names = SLOTS.filter((s) => servesSlot(p, s.key)).map((s, i) => (i ? s.name.toLowerCase() : s.name));
  return list(names);
}

/** The slots a connection is chosen for. */
export function usedBy(view: Assistant, id: string): SlotKey[] {
  return SLOTS.filter((s) => view[s.key]?.connection === id).map((s) => s.key);
}

/** "the brain", "speech-to-text and the brain": slots inside a sentence. */
export function slotWords(keys: SlotKey[]): string {
  return list(keys.map((k) => (k === "brain" ? "the brain" : SLOTS.find((s) => s.key === k)!.name.toLowerCase())));
}

/** The preset of the brain's connection, while a brain is chosen. */
export function brainPreset(view: Assistant): Preset | undefined {
  const connection = view.connections.find((c) => c.id === view.brain?.connection);
  return view.presets.find((p) => p.id === connection?.preset);
}

// pinna.v1.Delegation values (a generated TS enum, which `node --test` cannot load).
const DELEGATION = { toolLoop: 1, handOff: 2 } as const;

/**
 * Who runs the tools for the brain: the satellite (a tool loop, which can
 * offer the owner's MCP servers too) or the brain itself, an agent. The
 * Advanced setting wins over the preset; null while no brain is chosen.
 */
export function delegation(view: Assistant): "tool-loop" | "hand-off" | null {
  const preset = brainPreset(view);
  if (!preset) return null;
  const set = view.brainOverride?.delegation;
  if (set === DELEGATION.toolLoop) return "tool-loop";
  if (set === DELEGATION.handOff) return "hand-off";
  return preset.handOff ? "hand-off" : "tool-loop";
}

/**
 * Why the web search switch can't work with the brain as set up, or null when
 * it can. The satellite runs the search only for a brain it runs the tools for
 * (ADR 0017), and only for a preset that searches.
 */
export function webSearchBlocked(view: Assistant): string | null {
  const preset = brainPreset(view);
  if (!preset) return "Set up an Anthropic or OpenRouter brain under Services to search.";
  if (delegation(view) === "hand-off") return "The brain is an agent and searches with its own tools.";
  if (preset.id === "gemini")
    return "Gemini can't search here: Google's terms require showing its search suggestions on a screen. Choose an Anthropic or OpenRouter brain under Services to search.";
  if (!preset.webSearch)
    return `${presetName(preset.id)} can't search the web. Choose an Anthropic or OpenRouter brain under Services to search.`;
  return null;
}

/** Who bills a web search, beside its switch; empty for a preset that doesn't search. */
export function webSearchNote(view: Assistant): string {
  switch (brainPreset(view)?.id) {
    case "anthropic":
      return "Anthropic runs the search and charges each one to your Anthropic account.";
    case "openrouter":
      return "OpenRouter searches with Exa, which gets what the brain searches for, and charges each search to your OpenRouter credits.";
    default:
      return "";
  }
}

// pinna.v1.McpCredentialKind values.
const CREDENTIAL_KIND = { bearer: 1, basic: 2, header: 3 } as const;

/** How an MCP server signs in (ADR 0017): its credential's kind, or none. */
export type SignIn = "none" | "bearer" | "basic" | "header";

export const SIGN_INS: { id: SignIn; label: string }[] = [
  { id: "none", label: "None" },
  { id: "bearer", label: "Token" },
  { id: "basic", label: "User name and password" },
  { id: "header", label: "Header" },
];

/** The sign-in a stored credential is. */
export function signIn(c: Pick<McpServerCredential, "kind"> | undefined): SignIn {
  switch (c?.kind) {
    case CREDENTIAL_KIND.bearer:
      return "bearer";
    case CREDENTIAL_KIND.basic:
      return "basic";
    case CREDENTIAL_KIND.header:
      return "header";
    default:
      return "none";
  }
}

/** How a stored credential shows: what tells it apart, never its secret. */
export function signInShown(c: Pick<McpServerCredential, "kind" | "label" | "last4">): string {
  const end = c.last4 ? ` ••••${c.last4}` : "";
  switch (signIn(c)) {
    case "basic":
      return `set, as ${c.label}`;
    case "header":
      return `${c.label}, set${end}`;
    default:
      return `set${end}`;
  }
}

/** What the form's sign-in fields hold. */
export type SignInTyped = { token: string; user: string; password: string; name: string; value: string };

/** The typed credential, as SetMcpServerRequest.credential takes it;
 *  undefined while a field it needs is empty. A password is sent as typed;
 *  a token loses a "Bearer " it was copied with. */
export function typedCredential(kind: SignIn, t: SignInTyped) {
  // A token copied with its scheme, as servers' docs often show it.
  const token = t.token.trim().replace(/^bearer\s+/i, "");
  const user = t.user.trim();
  const name = t.name.trim();
  const value = t.value.trim();
  switch (kind) {
    case "bearer":
      return token ? { kind: { case: "bearer" as const, value: { token } } } : undefined;
    case "basic":
      return user && t.password ? { kind: { case: "basic" as const, value: { user, password: t.password } } } : undefined;
    case "header":
      return name && value ? { kind: { case: "header" as const, value: { name, value } } } : undefined;
    default:
      return undefined;
  }
}

/** A key typed, a key to remove, or the stored one kept. */
export type SecretEdit = { kind: "keep" } | { kind: "set"; value: string } | { kind: "clear" };

/** A SetConnection request's key fields for an edit. */
export function keyFields(e: SecretEdit): { key?: string; clearKey: boolean } {
  if (e.kind === "set") return { key: e.value, clearKey: false };
  return { clearKey: e.kind === "clear" };
}

/** The longest prompt, in characters (pinna-assist's PROMPT_MAX). */
export const PROMPT_MAX = 4000;

/** Characters as the satellite counts them: Unicode code points, not UTF-16 units. */
export function chars(text: string): number {
  return [...text].length;
}

/** "1,234 of 4,000" */
export function promptCount(text: string): string {
  const n = (x: number) => x.toLocaleString("en");
  return `${n(chars(text))} of ${n(PROMPT_MAX)}`;
}

/** A tool's name as a label: `play_url` reads "Play URL". */
export function toolLabel(name: string): string {
  // The generic rule would read "Web search".
  if (name === "web_search") return "Search the web";
  const words = name.split("_").map((w) => (w === "url" ? "URL" : w));
  const text = words.join(" ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Where a tool is offered, when not to both the brain and MCP clients. */
export function toolReach(t: Pick<DeviceTool, "brain" | "mcp">): string {
  if (t.brain && t.mcp) return "";
  return t.brain ? "For the brain only." : "For MCP clients only.";
}

/**
 * Whether a device tool is on: the owner's switch, else its default (ADR
 * 0017: a tool that ends in a restart starts off).
 */
export function toolOn(tools: Record<string, boolean>, t: Pick<DeviceTool, "name" | "offByDefault">): boolean {
  return tools[t.name] ?? !t.offByDefault;
}

// pinna.v1.ToolTopic values, in the order the Tools page lists them.
const TOPICS: readonly { topic: number; title: string }[] = [
  { topic: 1, title: "Volume, ring and microphone" },
  { topic: 2, title: "Music and radio" },
  { topic: 3, title: "Timers and reminders" },
  { topic: 4, title: "Time, weather and status" },
  { topic: 5, title: "Speech and messages" },
  { topic: 7, title: "Notes" },
  { topic: 8, title: "Calendar" },
  { topic: 6, title: "Mode and updates" },
];

/**
 * Pinna's tools by topic, in the page's order, each in the satellite's
 * order. A topic this dashboard doesn't know goes last, as "Other".
 */
export function toolTopics<T extends { topic: number }>(tools: T[]): { key: number; title: string; tools: T[] }[] {
  const known = new Set(TOPICS.map((t) => t.topic));
  const topics = TOPICS.map(({ topic, title }) => ({ key: topic, title, tools: tools.filter((t) => t.topic === topic) }));
  topics.push({ key: 0, title: "Other", tools: tools.filter((t) => !known.has(t.topic)) });
  return topics.filter((t) => t.tools.length);
}

/**
 * A folded list of switches in a few words: "All on", "All off", the one or
 * two that are off ("Install update is off"), else "5 of 7 on".
 */
export function switchesSummary(items: { label: string; on: boolean }[]): string {
  const off = items.filter((i) => !i.on);
  if (!off.length) return "All on";
  if (off.length === items.length) return "All off";
  if (off.length === 1) return `${off[0].label} is off`;
  if (off.length === 2) return `${off[0].label} and ${off[1].label} are off`;
  return `${items.length - off.length} of ${items.length} on`;
}

/**
 * How many of each MCP server's tools that are on the brain leaves out: it
 * takes BRAIN_TOOLS, Pinna's first, then the servers' in their order. By
 * server id; a server with none left out isn't in the map.
 */
export function brainLeftOut(view: {
  deviceTools: Pick<DeviceTool, "name" | "offByDefault" | "brain">[];
  tools: Record<string, boolean>;
  mcpServers: { id: string; enabled: boolean; listed: { name: string }[] }[];
}): Map<string, number> {
  let room = BRAIN_TOOLS - view.deviceTools.filter((t) => offeredToBrain(view.tools, t)).length;
  const out = new Map<string, number>();
  for (const s of view.mcpServers.filter((x) => x.enabled)) {
    const on = s.listed.filter((t) => mcpToolOn(view.tools, t.name)).length;
    const left = on - Math.max(0, Math.min(room, on));
    if (left > 0) out.set(s.id, left);
    room -= on;
  }
  return out;
}

/** The tools a search and the All, On or Off filter leave in a server's list. */
export function filterTools<T extends { name: string; description: string }>(
  listed: T[],
  switches: Record<string, boolean>,
  query: string,
  show: "all" | "on" | "off",
  ownName: (name: string) => string,
): T[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return listed.filter((t) => {
    if (show !== "all" && mcpToolOn(switches, t.name) !== (show === "on")) return false;
    const text = `${ownName(t.name)} ${t.description}`.toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** How many of Pinna's own tools are off, by the same rule as their switches. */
export function toolsOff(
  view: { deviceTools: Pick<DeviceTool, "name" | "offByDefault">[]; tools: Record<string, boolean> } | null | undefined,
): number {
  if (!view) return 0;
  return view.deviceTools.filter((t) => !toolOn(view.tools, t)).length;
}

/** The satellite's USB address (ADR 0009): not one other computers reach. */
const USB_HOST = "10.42.0.1";

/**
 * Where MCP clients on the network reach Pinna's MCP server: this page's own
 * address, unless the page was opened over USB; then the satellite's IPv4
 * address, or its .local name.
 */
export function mcpAddress(
  here: { protocol: string; host: string; hostname: string; port: string },
  ipv4: string | undefined,
  name: string,
): string {
  if (here.hostname !== USB_HOST) return `${here.protocol}//${here.host}/mcp`;
  const port = here.port ? `:${here.port}` : "";
  return `${here.protocol}//${ipv4 ?? `${name}.local`}${port}/mcp`;
}

/** The most calendar accounts a satellite keeps (ADR 0044). */
export const CALENDAR_ACCOUNTS_MAX = 8;
/** The longest name a calendar can have (ADR 0044). */
export const CALENDAR_NAME_MAX = 40;

/** pinna.v1.CalendarAccountKind values (a generated TS enum, which `node --test` cannot load). */
export const CALENDAR_KIND = { caldav: 1, subscription: 2 } as const;

/** A calendar account's kind as the page names it. */
export function calendarKindLabel(kind: number): string {
  return kind === CALENDAR_KIND.subscription ? "Subscription" : "CalDAV";
}

/** What a calendar's name needs before it is sent: 1 to 40 characters, and not another calendar's name. */
export function calendarNameProblem(name: string, others: string[]): string | null {
  const n = name.trim();
  if (!n) return "Enter a name.";
  if (chars(n) > CALENDAR_NAME_MAX) return `A name has at most ${CALENDAR_NAME_MAX} characters.`;
  // The satellite compares names without case, as the brain hears them.
  if (others.some((o) => o.toLowerCase() === n.toLowerCase())) return `Another calendar is called ${n}.`;
  return null;
}
