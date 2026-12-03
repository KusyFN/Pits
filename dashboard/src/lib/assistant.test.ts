import assert from "node:assert/strict";
import { test } from "node:test";

import type { Assistant, BrainOverride, Preset, ProviderConnection, SlotChoice } from "../gen/pinna/v1/assistant_pb.ts";
import type { AssistantStatus } from "../gen/pinna/v1/device_pb.ts";
import {
  brainLeftOut,
  brainToolsOn,
  addressKind,
  calendarKindLabel,
  calendarNameProblem,
  CALENDAR_KIND,
  CALENDAR_NAME_MAX,
  brainLabel,
  brainPreset,
  chars,
  connectionAddress,
  delegation,
  errorSlot,
  filterTools,
  failureText,
  hostOf,
  isStandalone,
  keyFields,
  keyShown,
  mcpName,
  signIn,
  signInShown,
  typedCredential,
  mcpStatus,
  mcpAddress,
  mcpToolOn,
  MODE,
  presetName,
  PROMPT_MAX,
  promptCount,
  servesWords,
  slotLines,
  slotName,
  slotWords,
  switchesSummary,
  toolLabel,
  toolOn,
  toolReach,
  toolsOff,
  toolTopics,
  usedBy,
  webSearchBlocked,
  webSearchNote,
} from "./assistant.ts";

// node's type stripping can't run the generated module (it holds a TS enum),
// so the tests build message shapes by hand.
const status = (over: Partial<AssistantStatus> = {}): AssistantStatus => ({
  $typeName: "pinna.v1.AssistantStatus",
  ready: false,
  sttReady: false,
  brainReady: false,
  ttsReady: false,
  label: "",
  lastError: "",
  lastErrorSlot: "",
  lastErrorPreset: "",
  lastErrorUnixMs: 0n,
  ...over,
});
const connection = (id: string, preset: string): ProviderConnection => ({
  $typeName: "pinna.v1.ProviderConnection",
  id,
  preset,
  baseUrl: "https://api.example.com/v1",
  revision: 1n,
  keySet: true,
  keyLast4: "abcd",
});
const slot = (conn: string, model: string, ready = true): SlotChoice => ({
  $typeName: "pinna.v1.SlotChoice",
  connection: conn,
  model,
  ready,
  speechModel: "",
});
const preset = (id: string, over: Partial<Preset> = {}): Preset => ({
  $typeName: "pinna.v1.Preset",
  id,
  baseUrl: "https://api.example.com/v1",
  stt: false,
  brain: true,
  tts: false,
  model: "",
  handOff: false,
  thinking: false,
  ttsModel: "",
  webSearch: false,
  ...over,
});
const view = (over: Partial<Assistant> = {}): Assistant =>
  ({
    $typeName: "pinna.v1.Assistant",
    ready: false,
    connections: [],
    language: "",
    followUps: true,
    tools: {},
    stations: [],
    mcpServers: [],
    agents: [],
    presets: [],
    ackSpoken: "One moment.",
    voiceRules: "",
    deviceTools: [],
    ...over,
  }) as Assistant;

test("the mode comes from Status", () => {
  assert.equal(isStandalone({ mode: MODE.standalone }), true);
  assert.equal(isStandalone({ mode: MODE.homeAssistant }), false);
  assert.equal(isStandalone(null), false);
});

test("services by the names people know them", () => {
  assert.equal(presetName("openai"), "OpenAI");
  assert.equal(presetName("lmstudio"), "LM Studio");
  assert.equal(presetName("custom"), "Other server");
  assert.equal(presetName("martian"), "martian");
  assert.equal(slotName("gpt-4o-mini", "openai"), "gpt-4o-mini via OpenAI");
  // OpenClaw chooses its own model.
  assert.equal(slotName("", "openclaw"), "OpenClaw");
  assert.equal(brainLabel("anthropic: claude-sonnet-4-5"), "claude-sonnet-4-5 via Anthropic");
  assert.equal(brainLabel("openclaw: "), "OpenClaw");
  assert.equal(brainLabel("something else"), "something else");
  assert.equal(brainLabel(""), "");
});

test("the checklist: ready, not checked, failed on this page, not set up", () => {
  const v = view({
    connections: [connection("openai-1", "openai"), connection("anthropic-1", "anthropic")],
    stt: slot("openai-1", "whisper-1"),
    brain: slot("anthropic-1", "claude-x", false),
  });
  const lines = slotLines(status({ sttReady: true }), v);

  assert.deepEqual(
    lines.map((l) => [l.key, l.word, l.tone]),
    [
      ["stt", "Ready", "ok"],
      ["brain", "Not checked", "caution"],
      ["tts", "Not set up", "caution"],
    ],
  );
  assert.equal(lines[0].detail, "whisper-1 via OpenAI");
  assert.equal(lines[1].detail, "claude-x via Anthropic: its connection changed since the last check. Check it again.");
  assert.equal(lines[2].detail, "Choose a connection and a voice.");

  const failed = slotLines(status({ sttReady: true }), v, { brain: "The key is wrong. Enter it again." });
  assert.deepEqual([failed[1].word, failed[1].tone, failed[1].detail], [
    "Check failed",
    "danger",
    "The key is wrong. Enter it again.",
  ]);
});

test("Status decides readiness; without the view the slots are only ready or not", () => {
  const stale = view({ connections: [connection("openai-1", "openai")], tts: slot("openai-1", "nova", true) });
  assert.equal(slotLines(status(), stale)[2].word, "Not checked");

  const lines = slotLines(status({ ready: true, sttReady: true, brainReady: true, ttsReady: true }), null);
  assert.ok(lines.every((l) => l.ready && l.detail === "Passed its check."));
  assert.deepEqual(
    slotLines(undefined, stale).map((l) => l.ready),
    [false, false, true],
  );
});

const failed = (slot: string, preset = "custom", ms = 0n) => ({
  lastError: "The service can't be reached.",
  lastErrorSlot: slot,
  lastErrorPreset: preset,
  lastErrorUnixMs: ms,
});

test("a failure names its slot", () => {
  assert.equal(errorSlot(failed("brain")), "brain");
  assert.equal(errorSlot(failed("stt")), "stt");
  assert.equal(errorSlot(failed("tool")), "tool");
  assert.equal(errorSlot(failed("something else")), null);
  assert.equal(errorSlot({ ...failed("brain"), lastError: "" }), null);
  assert.equal(errorSlot(undefined), null);
});

test("a failure reads as what failed, through which service, when and why", () => {
  assert.equal(
    failureText(failed("brain", "custom", 1_794_966_900_000n), "UTC"),
    `The brain (Other server) failed at ${new Date(1_794_966_900_000).toLocaleTimeString(undefined, {
      hour: "2-digit",
      minute: "2-digit",
      timeZone: "UTC",
    })}. The service can't be reached.`,
  );
  assert.equal(failureText(failed("stt", "")), "Speech-to-text failed. The service can't be reached.");
  assert.equal(failureText(undefined), "");
});

test("a server shows by host and port, a key by its last four characters", () => {
  assert.equal(hostOf("https://api.openai.com/v1"), "api.openai.com");
  assert.equal(hostOf("http://192.168.1.20:11434/v1"), "192.168.1.20:11434");
  assert.equal(hostOf("not a url"), "not a url");
  assert.equal(keyShown({ keySet: true, keyLast4: "abcd" }), "key ••••abcd");
  assert.equal(keyShown({ keySet: false, keyLast4: "" }), "no key");
});

test("the address a preset asks for follows its placeholders", () => {
  assert.equal(addressKind("https://api.openai.com/v1"), "fixed");
  assert.equal(addressKind("http://<host>:11434/v1"), "host");
  assert.equal(addressKind("http://<host>:<port>/v1"), "host-port");
  assert.equal(addressKind(""), "url");
});

test("slots in words", () => {
  assert.equal(servesWords({ stt: true, brain: true, tts: true }), "Speech-to-text, brain and text-to-speech");
  assert.equal(servesWords({ stt: true, brain: false, tts: true }), "Speech-to-text and text-to-speech");
  assert.equal(slotWords(["brain"]), "the brain");
  assert.equal(slotWords(["stt", "brain", "tts"]), "speech-to-text, the brain and text-to-speech");
  const v = view({ stt: slot("openai-1", "whisper-1"), tts: slot("openai-1", "nova"), brain: slot("x-1", "m") });
  assert.deepEqual(usedBy(v, "openai-1"), ["stt", "tts"]);
  assert.deepEqual(usedBy(v, "gone"), []);
});

test("who runs the tools: the Advanced setting, else the brain's preset", () => {
  const over = (delegation: number): BrainOverride => ({
    $typeName: "pinna.v1.BrainOverride",
    delegation,
    history: 0,
    historyLimit: 0,
    reasoning: 0,
  });
  const base = view({
    connections: [connection("openai-1", "openai"), connection("hermes-1", "hermes")],
    presets: [preset("openai"), preset("hermes", { handOff: true })],
  });
  assert.equal(delegation(base), null);
  assert.equal(brainPreset(base), undefined);
  assert.equal(brainPreset({ ...base, brain: slot("hermes-1", "hermes") })?.id, "hermes");
  assert.equal(delegation({ ...base, brain: slot("openai-1", "gpt") }), "tool-loop");
  assert.equal(delegation({ ...base, brain: slot("hermes-1", "hermes") }), "hand-off");
  assert.equal(delegation({ ...base, brain: slot("hermes-1", "hermes"), brainOverride: over(1) }), "tool-loop");
  assert.equal(delegation({ ...base, brain: slot("openai-1", "gpt"), brainOverride: over(2) }), "hand-off");
  assert.equal(delegation({ ...base, brain: slot("openai-1", "gpt"), brainOverride: over(0) }), "tool-loop");
});

test("the web search switch says why the brain can't search", () => {
  const base = view({
    connections: [
      connection("openai-1", "openai"),
      connection("hermes-1", "hermes"),
      connection("claude-1", "anthropic"),
      connection("gemini-1", "gemini"),
    ],
    presets: [
      preset("openai"),
      preset("hermes", { handOff: true }),
      preset("anthropic", { webSearch: true }),
      preset("gemini"),
    ],
  });
  assert.equal(webSearchBlocked(base), "Set up an Anthropic or OpenRouter brain under Services to search.");
  assert.equal(
    webSearchBlocked({ ...base, brain: slot("hermes-1", "hermes") }),
    "The brain is an agent and searches with its own tools.",
  );
  assert.equal(
    webSearchBlocked({ ...base, brain: slot("gemini-1", "gemini-2.5-flash") }),
    "Gemini can't search here: Google's terms require showing its search suggestions on a screen. Choose an Anthropic or OpenRouter brain under Services to search.",
  );
  assert.equal(
    webSearchBlocked({ ...base, brain: slot("openai-1", "gpt") }),
    "OpenAI can't search the web. Choose an Anthropic or OpenRouter brain under Services to search.",
  );
  assert.equal(webSearchBlocked({ ...base, brain: slot("claude-1", "claude") }), null);
});

test("the web search switch names who bills the search", () => {
  const base = view({
    connections: [
      connection("claude-1", "anthropic"),
      connection("router-1", "openrouter"),
      connection("openai-1", "openai"),
    ],
    presets: [preset("anthropic", { webSearch: true }), preset("openrouter", { webSearch: true }), preset("openai")],
  });
  assert.equal(
    webSearchNote({ ...base, brain: slot("claude-1", "claude") }),
    "Anthropic runs the search and charges each one to your Anthropic account.",
  );
  assert.equal(
    webSearchNote({ ...base, brain: slot("router-1", "model") }),
    "OpenRouter searches with Exa, which gets what the brain searches for, and charges each search to your OpenRouter credits.",
  );
  assert.equal(webSearchNote({ ...base, brain: slot("openai-1", "gpt") }), "");
  assert.equal(webSearchNote(base), "");
});

test("a key edit becomes the request's key fields", () => {
  assert.deepEqual(keyFields({ kind: "set", value: "sk-1" }), { key: "sk-1", clearKey: false });
  assert.deepEqual(keyFields({ kind: "clear" }), { clearKey: true });
  assert.deepEqual(keyFields({ kind: "keep" }), { clearKey: false });
});

test("the prompt counts characters as the satellite does", () => {
  assert.equal(chars("Grüß dich 👋"), 11);
  assert.equal(promptCount(""), "0 of 4,000");
  assert.equal(promptCount("a".repeat(1234)), "1,234 of 4,000");
  assert.equal(PROMPT_MAX, 4000);
});

test("tools by name and reach", () => {
  assert.equal(toolLabel("set_reply_volume"), "Set reply volume");
  assert.equal(toolLabel("play_url"), "Play URL");
  assert.equal(toolLabel("time"), "Time");
  assert.equal(toolLabel("web_search"), "Search the web");
  assert.equal(toolReach({ brain: true, mcp: true }), "");
  assert.equal(toolReach({ brain: true, mcp: false }), "For the brain only.");
  assert.equal(toolReach({ brain: false, mcp: true }), "For MCP clients only.");
});

test("a tool is on unless it starts off, and the owner's switch decides", () => {
  const timer = { name: "set_timer", offByDefault: false };
  const install = { name: "install_update", offByDefault: true };
  assert.equal(toolOn({}, timer), true);
  assert.equal(toolOn({}, install), false);
  assert.equal(toolOn({ install_update: true }, install), true);
  assert.equal(toolOn({ set_timer: false }, timer), false);
  // The Assistant page counts a tool that starts off and was never switched.
  const deviceTools = [timer, install];
  assert.equal(toolsOff({ deviceTools, tools: {} }), 1);
  assert.equal(toolsOff({ deviceTools, tools: { install_update: true } }), 0);
  assert.equal(toolsOff({ deviceTools, tools: { set_timer: false } }), 2);
  assert.equal(toolsOff(null), 0);
});

test("the MCP address is this page's, except over USB", () => {
  const page = (host: string, port = "") => ({
    protocol: "http:",
    host: port ? `${host}:${port}` : host,
    hostname: host,
    port,
  });
  assert.equal(mcpAddress(page("pinna-a1b2c3.local"), "192.168.1.30", "pinna-a1b2c3"), "http://pinna-a1b2c3.local/mcp");
  assert.equal(mcpAddress(page("192.168.1.30", "8080"), undefined, "x"), "http://192.168.1.30:8080/mcp");
  assert.equal(mcpAddress(page("10.42.0.1"), "192.168.1.30", "pinna-a1b2c3"), "http://192.168.1.30/mcp");
  assert.equal(mcpAddress(page("10.42.0.1"), undefined, "pinna-a1b2c3"), "http://pinna-a1b2c3.local/mcp");
});

test("a hosted service shows its host, a server the owner named its whole address", () => {
  const presets = [
    { id: "openai", baseUrl: "https://api.openai.com/v1" },
    { id: "custom", baseUrl: "" },
  ] as Parameters<typeof connectionAddress>[1];
  assert.equal(connectionAddress({ preset: "openai", baseUrl: "https://api.openai.com/v1" }, presets), "api.openai.com");
  assert.equal(
    connectionAddress({ preset: "custom", baseUrl: "http://192.168.1.5:8000" }, presets),
    "http://192.168.1.5:8000",
  );
});

test("an MCP server's name is made a name the brain can use", () => {
  assert.equal(mcpName(" Home Assistant "), "home-assistant");
  assert.equal(mcpName("home_lab"), "home-lab");
  assert.equal(mcpName("Büro 2"), "b-ro-2");
  assert.equal(mcpName("---"), "");
});

test("an MCP server says how it answered", () => {
  const listed = (n: number) => Array.from({ length: n }, (_, i) => ({ name: `home_t${i}` }));
  const server = (tools: number, problem = "", enabled = true) => ({ enabled, tools, problem, listed: listed(tools) });
  assert.deepEqual(mcpStatus(server(12), {}), { text: "12 of 12 tools on", failed: false });
  assert.deepEqual(mcpStatus(server(12), { home_t0: false, home_t1: true }), {
    text: "11 of 12 tools on",
    failed: false,
  });
  assert.deepEqual(mcpStatus(server(1), {}), { text: "1 of 1 tool on", failed: false });
  assert.deepEqual(mcpStatus(server(0, "The MCP server is unreachable."), {}), {
    text: "The MCP server is unreachable.",
    failed: true,
  });
  assert.deepEqual(mcpStatus(server(0), {}), { text: "Not asked yet", failed: false });
  assert.deepEqual(mcpStatus(server(3, "", false), {}), { text: "Off", failed: false });
});

test("the brain's tools are Pinna's it takes and the on servers' that are on", () => {
  const deviceTools = [
    { name: "set_timer", offByDefault: false, brain: true },
    { name: "install_update", offByDefault: true, brain: true },
    { name: "only_for_clients", offByDefault: false, brain: false },
    { name: "web_search", offByDefault: true, brain: true },
  ];
  const mcpServers = [
    { enabled: true, listed: [{ name: "home_a" }, { name: "home_b" }] },
    { enabled: false, listed: [{ name: "mail_a" }] },
  ];
  assert.equal(brainToolsOn({ deviceTools, tools: {}, mcpServers }), 3);
  assert.equal(brainToolsOn({ deviceTools, tools: { home_b: false, install_update: true }, mcpServers }), 3);
  assert.equal(brainToolsOn({ deviceTools, tools: { mail_a: true }, mcpServers }), 3);
  assert.equal(brainToolsOn({ deviceTools, tools: { web_search: true }, mcpServers }), 3);
  assert.equal(mcpToolOn({}, "home_a"), true);
  assert.equal(mcpToolOn({ home_a: false }, "home_a"), false);
});

test("Pinna's tools are listed by topic in the page's order, an unknown topic last", () => {
  const tools = [
    { name: "install_update", topic: 6 },
    { name: "save_note", topic: 7 },
    { name: "set_volume", topic: 1 },
    { name: "from_a_newer_satellite", topic: 99 },
    { name: "change_volume", topic: 1 },
  ];
  assert.deepEqual(
    toolTopics(tools).map((t) => [t.title, t.tools.map((x) => x.name)]),
    [
      ["Volume, ring and microphone", ["set_volume", "change_volume"]],
      ["Notes", ["save_note"]],
      ["Mode and updates", ["install_update"]],
      ["Other", ["from_a_newer_satellite"]],
    ],
  );
});

test("a folded topic names the one or two switches that are off", () => {
  const items = (...on: boolean[]) => on.map((x, i) => ({ label: `Tool ${i}`, on: x }));
  assert.equal(switchesSummary(items(true, true, true)), "All on");
  assert.equal(switchesSummary(items(false, false)), "All off");
  assert.equal(switchesSummary(items(true, false, true)), "Tool 1 is off");
  assert.equal(switchesSummary(items(false, true, false)), "Tool 0 and Tool 2 are off");
  assert.equal(switchesSummary(items(false, true, false, false)), "1 of 4 on");
});

test("the brain leaves out the servers' tools past its limit, the last server's first", () => {
  const deviceTools = Array.from({ length: 30 }, (_, i) => ({ name: `own_${i}`, offByDefault: false, brain: true }));
  const listed = (prefix: string, n: number) => Array.from({ length: n }, (_, i) => ({ name: `${prefix}_${i}` }));
  const mcpServers = [
    { id: "home", enabled: true, listed: listed("home", 30) },
    { id: "off", enabled: false, listed: listed("off", 50) },
    { id: "mail", enabled: true, listed: listed("mail", 10) },
  ];
  assert.deepEqual([...brainLeftOut({ deviceTools, tools: {}, mcpServers })], [["mail", 6]]);
  const fewer = { home_0: false, home_1: false, home_2: false, home_3: false };
  assert.deepEqual([...brainLeftOut({ deviceTools, tools: fewer, mcpServers })], [["mail", 2]]);
  const crowded = { deviceTools, tools: {}, mcpServers: [{ id: "big", enabled: true, listed: listed("big", 40) }, ...mcpServers] };
  assert.deepEqual([...brainLeftOut(crowded)], [["big", 6], ["home", 30], ["mail", 10]]);
  // The web search switch is never one of the brain's tools.
  const searching = { deviceTools: [...deviceTools, { name: "web_search", offByDefault: true, brain: true }], tools: { web_search: true }, mcpServers };
  assert.deepEqual([...brainLeftOut(searching)], [["mail", 6]]);
});

test("a server's tools are found by every word of the search, among those the filter shows", () => {
  const listed = [
    { name: "home_get_state", description: "Read an entity's state." },
    { name: "home_set_state", description: "Change an entity." },
    { name: "home_restart", description: "Restart Home Assistant." },
  ];
  const own = (n: string) => n.slice("home_".length);
  const names = (ts: { name: string }[]) => ts.map((t) => t.name);
  assert.deepEqual(names(filterTools(listed, {}, "", "all", own)), names(listed));
  assert.deepEqual(names(filterTools(listed, {}, "state", "all", own)), ["home_get_state", "home_set_state"]);
  assert.deepEqual(names(filterTools(listed, {}, "entity  CHANGE", "all", own)), ["home_set_state"]);
  assert.deepEqual(names(filterTools(listed, {}, "home", "all", own)), ["home_restart"]);
  assert.deepEqual(names(filterTools(listed, { home_restart: false }, "", "off", own)), ["home_restart"]);
  assert.deepEqual(names(filterTools(listed, { home_restart: false }, "", "on", own)), ["home_get_state", "home_set_state"]);
});

test("a stored MCP credential shows what tells it apart, never its secret", () => {
  assert.equal(signIn(undefined), "none");
  assert.equal(signIn({ kind: 1 } as never), "bearer");
  assert.equal(signInShown({ kind: 1, label: "", last4: "1234" } as never), "set ••••1234");
  assert.equal(signInShown({ kind: 1, label: "", last4: "" } as never), "set");
  assert.equal(signInShown({ kind: 2, label: "simon", last4: "" } as never), "set, as simon");
  assert.equal(signInShown({ kind: 3, label: "X-API-Key", last4: "5678" } as never), "X-API-Key, set ••••5678");
});

test("a typed MCP credential needs every field its kind has", () => {
  const empty = { token: "", user: "", password: "", name: "", value: "" };
  assert.equal(typedCredential("none", { ...empty, token: "t" }), undefined);
  assert.equal(typedCredential("bearer", { ...empty, token: "  " }), undefined);
  assert.deepEqual(typedCredential("bearer", { ...empty, token: " tok " }), {
    kind: { case: "bearer", value: { token: "tok" } },
  });
  assert.deepEqual(typedCredential("bearer", { ...empty, token: "Bearer  tok" }), {
    kind: { case: "bearer", value: { token: "tok" } },
  });
  assert.equal(typedCredential("basic", { ...empty, user: "me" }), undefined);
  assert.deepEqual(typedCredential("basic", { ...empty, user: " me ", password: " pw " }), {
    kind: { case: "basic", value: { user: "me", password: " pw " } },
  });
  assert.equal(typedCredential("header", { ...empty, name: "X-API-Key" }), undefined);
  assert.deepEqual(typedCredential("header", { ...empty, name: " X-API-Key ", value: " k " }), {
    kind: { case: "header", value: { name: "X-API-Key", value: "k" } },
  });
});

test("a calendar account's kind is named, and a calendar's name is checked as the satellite checks it", () => {
  assert.equal(calendarKindLabel(CALENDAR_KIND.caldav), "CalDAV");
  assert.equal(calendarKindLabel(CALENDAR_KIND.subscription), "Subscription");
  assert.equal(calendarNameProblem("  Family ", ["Work"]), null);
  assert.equal(calendarNameProblem("   ", []), "Enter a name.");
  assert.equal(calendarNameProblem("🙂".repeat(CALENDAR_NAME_MAX), []), null);
  assert.equal(calendarNameProblem("x".repeat(CALENDAR_NAME_MAX + 1), []), "A name has at most 40 characters.");
  assert.equal(calendarNameProblem("Home", ["Work", "Home"]), "Another calendar is called Home.");
  assert.equal(calendarNameProblem("home", ["Home"]), "Another calendar is called home.");
});
