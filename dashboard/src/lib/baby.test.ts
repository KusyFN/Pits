import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BABY_LINK,
  BABY_MODE,
  babyMonitorSummary,
  modeText,
  onText,
  playedByText,
  playingText,
  roomTitle,
  roomsOn,
  sensitivityName,
} from "./baby.ts";

const now = new Date(2026, 11, 4, 20, 15);
const at = (h: number, m: number) => new Date(2026, 11, 4, h, m).getTime();

test("the satellite's line says off, or the local time it went on", () => {
  assert.equal(onText({ on: false, onSinceUnixMs: 0 }, now), "Off");
  assert.equal(
    onText({ on: true, onSinceUnixMs: BigInt(at(19, 42)) }, now),
    "On since 19:42",
  );
  assert.equal(
    onText({ on: true, onSinceUnixMs: at(7, 5) }, now),
    "On since 07:05",
  );
});

test("the playing line follows the link", () => {
  const room = {
    mac: "02:00:00:5c:17:a3",
    name: "Nursery",
    linkSinceUnixMs: at(19, 42),
  };
  assert.equal(
    playingText({ ...room, link: BABY_LINK.connecting }, now),
    "Connecting to Nursery",
  );
  assert.equal(
    playingText({ ...room, link: BABY_LINK.connected }, now),
    "Playing Nursery",
  );
  assert.equal(
    playingText({ ...room, link: BABY_LINK.muted }, now),
    "Nursery's microphones are off",
  );
  assert.equal(
    playingText({ ...room, link: BABY_LINK.lost }, now),
    "Link to Nursery lost since 19:42",
  );
});

test("a room without a name is named by its MAC", () => {
  const line = playingText(
    {
      mac: "02:00:00:5c:17:a3",
      name: "",
      link: BABY_LINK.connected,
      linkSinceUnixMs: 0,
    },
    now,
  );
  assert.equal(line, "Playing 02:00:00:5c:17:a3");
});

test("only other members with the baby monitor on can be played", () => {
  const members = [
    { name: "Kitchen", thisSatellite: true, babyMonitor: true },
    { name: "Nursery", thisSatellite: false, babyMonitor: true },
    { name: "Bedroom", thisSatellite: false, babyMonitor: false },
    { name: "Hall", thisSatellite: false, babyMonitor: undefined },
  ];
  assert.deepEqual(
    roomsOn(members).map((m) => m.name),
    ["Nursery"],
  );
});

test("sensitivity is medium until it is set", () => {
  assert.equal(sensitivityName(undefined), "medium");
  assert.equal(sensitivityName(0), "medium");
  assert.equal(sensitivityName(1), "low");
  assert.equal(sensitivityName(3), "high");
});

test("the Assistant row says what the baby monitor needs first", () => {
  assert.deepEqual(babyMonitorSummary({ on: true }, false, true), {
    hint: "Needs standalone mode",
  });
  assert.deepEqual(babyMonitorSummary({ on: true }, true, false), {
    hint: "Needs a satellite group",
  });
  // Before the group's view is read, the row doesn't say that a group is missing.
  assert.deepEqual(babyMonitorSummary({ on: true }, true, undefined), {
    hint: "A satellite in a child's room that another member plays",
  });
  assert.deepEqual(babyMonitorSummary({ on: false }, true, true), {
    value: "Off",
    hint: "Hold Action for 2 seconds on this satellite to turn it on",
  });
  assert.deepEqual(babyMonitorSummary({ on: true }, true, true), {
    value: "On",
    hint: "Other members can play this room",
  });
  assert.deepEqual(
    babyMonitorSummary(
      { on: true, playing: { name: "Nursery", mac: "" } },
      true,
      true,
    ),
    {
      value: "On",
      hint: "Playing Nursery",
    },
  );
  // A satellite whose own baby monitor is off still says which room it plays.
  assert.deepEqual(
    babyMonitorSummary(
      { on: false, playing: { name: "Nursery", mac: "" } },
      true,
      true,
    ),
    {
      value: "Off",
      hint: "Playing Nursery",
    },
  );
});

test("the Overview's card names when the room went on and who plays it", () => {
  assert.equal(roomTitle(BigInt(at(19, 42)), now), "Baby monitor on since 19:42");
  assert.equal(playedByText([]), "No other member plays this room.");
  assert.equal(playedByText(["Kitchen"]), "Played by Kitchen");
  assert.equal(playedByText(["Kitchen", "Bedroom"]), "Played by Kitchen, Bedroom");
});

test("the Overview's card says what the mode plays", () => {
  assert.equal(modeText(BABY_MODE.onNoise), "On noise: the room plays only while it is loud.");
  assert.equal(modeText(BABY_MODE.always), "Always: the room plays all the time.");
  // A mode the dashboard doesn't know reads as the default.
  assert.equal(modeText(0), "On noise: the room plays only while it is loud.");
});
