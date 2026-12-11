import assert from "node:assert/strict";
import { test } from "node:test";

import type { DotsError, DotsStatus } from "../gen/pinna/v1/dots_pb.ts";
import {
  DOTS_ERROR,
  DOTS_LINK,
  DOTS_PHASE,
  EVERY_WAKE_WORD,
  LIMITS,
  addressProblem,
  errorAdvice,
  inCall,
  inRange,
  linkText,
  phaseText,
  wakeWordChoices,
} from "./dots.ts";

const now = new Date(2026, 11, 11, 20, 0);
// Plain objects stand in for the messages: the helpers read only these fields.
const status = (f: Record<string, unknown>) =>
  ({ link: 0, phase: 0, backend: "", retryInS: 0, callSinceMs: 0n, lastConnectedMs: 0n, ...f }) as unknown as DotsStatus;
const error = (f: Record<string, unknown>) => ({ kind: 0, code: "", message: "", atMs: 0n, ...f }) as unknown as DotsError;

test("the link line names the backend, the wait, or off", () => {
  assert.equal(linkText(undefined), "Off");
  assert.equal(
    linkText(status({ link: DOTS_LINK.connected, backend: "chatgpt-dot-call" })),
    "Connected to chatgpt-dot-call",
  );
  assert.equal(
    linkText(status({ link: DOTS_LINK.waiting, retryInS: 8 })),
    "Not connected. Next attempt in 8 s.",
  );
});

test("the call line uses the phase words", () => {
  assert.equal(phaseText(status({ phase: DOTS_PHASE.idle }), now), "No call");
  assert.equal(phaseText(status({ phase: DOTS_PHASE.connecting }), now), "Opening a call");
  assert.match(
    phaseText(
      status({
        phase: DOTS_PHASE.speaking,
        callSinceMs: BigInt(new Date(2026, 11, 11, 19, 58).getTime()),
      }),
      now,
    ),
    /^Speaking, in a call since /,
  );
  assert.equal(inCall(status({ phase: DOTS_PHASE.listening })), true);
  assert.equal(inCall(status({ phase: DOTS_PHASE.idle })), false);
});

test("an expired ChatGPT sign-in says to sign in again on the bridge", () => {
  const e = error({ kind: DOTS_ERROR.loginNeeded });
  assert.match(errorAdvice(e), /dotdot login/);
});

test("the mirrored values match the generated enums' numbers", async () => {
  // The .proto is the source: a renumbering there must fail here.
  const { readFile } = await import("node:fs/promises");
  const proto = await readFile(new URL("../../../proto/pinna/v1/dots.proto", import.meta.url), "utf8");
  const num = (name: string) => Number(new RegExp(`${name} = (\\d+);`).exec(proto)?.[1]);
  assert.equal(DOTS_LINK.connected, num("DOTS_LINK_CONNECTED"));
  assert.equal(DOTS_LINK.waiting, num("DOTS_LINK_WAITING"));
  assert.equal(DOTS_PHASE.speaking, num("DOTS_CALL_PHASE_SPEAKING"));
  assert.equal(DOTS_ERROR.loginNeeded, num("DOTS_ERROR_KIND_LOGIN_NEEDED"));
  assert.equal(DOTS_ERROR.settings, num("DOTS_ERROR_KIND_SETTINGS"));
  assert.equal(DOTS_ERROR.incompatible, num("DOTS_ERROR_KIND_INCOMPATIBLE"));
});

test("the wake word choices keep a saved word that is no longer active", () => {
  const available = [
    { id: "okay_nabu", phrase: "Okay Nabu" },
    { id: "hey_dot", phrase: "Hey Dot" },
  ];
  const choices = wakeWordChoices(["okay_nabu"], available, "hey_dot");
  assert.deepEqual(
    choices.map((c) => c.id),
    ["", EVERY_WAKE_WORD, "okay_nabu", "hey_dot"],
  );
  assert.equal(choices[3].label, "Hey Dot (not active)");
});

test("addresses and limits are checked as the satellite checks them", () => {
  assert.equal(addressProblem("ws://100.64.0.5:8765/ws"), null);
  assert.equal(addressProblem("wss://bridge.example.ts.net"), null);
  assert.match(addressProblem("http://10.0.0.1") ?? "", /ws:\/\//);
  assert.match(addressProblem("ws://u:p@10.0.0.1") ?? "", /token/);
  // A literal public IPv4 address over ws:// is refused here as on the satellite.
  assert.match(addressProblem("ws://8.8.8.8:8765/ws") ?? "", /unencrypted/);
  assert.equal(addressProblem("wss://8.8.8.8:8765/ws"), null);
  assert.equal(addressProblem("ws://192.168.1.20:8765/ws"), null);
  assert.equal(addressProblem("ws://172.20.0.2:8765/ws"), null);
  assert.match(addressProblem("ws://172.32.0.2:8765/ws") ?? "", /unencrypted/);
  assert.equal(inRange(90, LIMITS.idle), true);
  assert.equal(inRange(5, LIMITS.idle), false);
  assert.equal(inRange(1.5, LIMITS.maxCall), false);
});
