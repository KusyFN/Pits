import assert from "node:assert/strict";
import { test } from "node:test";

import { callElapsed, callEnd, callHint, callTitle, hangUpLabel } from "./call.ts";

const ringing = 1;
const calling = 2;
const connected = 3;
const ended = 4;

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

test("the time says whether it rings or is connected, and nothing once it ended", () => {
  const since = 1_000_000;
  assert.equal(callElapsed(ringing, since, since), "Ringing for 00:00. It stops after 30 seconds.");
  assert.equal(callElapsed(calling, since, since + 12_900), "Ringing for 00:12. It stops after 30 seconds.");
  assert.equal(callElapsed(connected, since, since + 3_872_000), "Connected for 1:04:32.");
  assert.equal(callElapsed(ended, since, since + 1_000), undefined);
});

test("an ended call names the member and says why", () => {
  const call = { state: ended, name: "Kitchen", everyone: false, end: 8, refusal: 0 };
  assert.equal(callTitle(call), "Call with Kitchen ended");
  assert.equal(callEnd(call), "The other satellite's sound stopped arriving. Check the Wi-Fi of both satellites.");
  assert.equal(callEnd({ ...call, end: 10, refusal: 3 }), "Kitchen is busy.");
  assert.equal(callEnd({ ...call, end: 10, refusal: 5 }), "Kitchen has a dashboard password, and this satellite has none.");
  assert.equal(callHint(call), undefined);
});

test("a ring to every member that every member refused says so", () => {
  const call = { state: ended, name: "", everyone: true, end: 10, refusal: 0 };
  assert.equal(callTitle(call), "Call to every member ended");
  assert.equal(callEnd(call), "Every member refused the call.");
});

test("a call under way gives no reason", () => {
  assert.equal(callEnd({ state: connected, name: "Kitchen", everyone: false, end: 0, refusal: 0 }), undefined);
});
