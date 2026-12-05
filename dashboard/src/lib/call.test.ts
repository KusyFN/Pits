import assert from "node:assert/strict";
import { test } from "node:test";

import { callFor, callHint, callTitle, hangUpLabel } from "./call.ts";

const ringing = 1;
const calling = 2;
const connected = 3;

test("the heading names the other side in each state", () => {
  assert.equal(callTitle({ state: ringing, name: "Kitchen" }), "Call from Kitchen");
  assert.equal(callTitle({ state: calling, name: "Kitchen" }), "Calling Kitchen");
  assert.equal(callTitle({ state: connected, name: "Kitchen" }), "In a call with Kitchen");
});

test("a call to every member has no name until one answers", () => {
  assert.equal(callTitle({ state: calling, name: "" }), "Calling every member");
});

test("only a ring tells how to answer, and it is declined rather than hung up", () => {
  assert.equal(
    callHint({ state: ringing, everyone: false }),
    "Press Action or say the wake word on this satellite to answer.",
  );
  assert.equal(callHint({ state: calling, everyone: false }), undefined);
  assert.equal(callHint({ state: connected, everyone: false }), undefined);
  assert.equal(hangUpLabel(ringing), "Decline");
  assert.equal(hangUpLabel(calling), "Hang up");
  assert.equal(hangUpLabel(connected), "Hang up");
});

test("a ring to every member is answered with Action only", () => {
  assert.equal(callHint({ state: ringing, everyone: true }), "Press Action on this satellite to answer.");
});

test("the length counts up from when the state began", () => {
  const since = 1_000_000;
  assert.equal(callFor(since, since), "00:00");
  assert.equal(callFor(since, since + 42_900), "00:42");
  assert.equal(callFor(since, since + 3_872_000), "1:04:32");
});
