import assert from "node:assert/strict";
import { test } from "node:test";

import { newestStable, nextVersion, pickVersions, releaseTags } from "./docs-archive.mjs";

const TAGS = [
  "v0.3.0",
  "v0.4.0-beta.1",
  "v0.4.0-beta.3",
  "v0.5.0-beta.2",
  "v0.5.0",
  "v0.6.0-beta.4",
  "v0.6.0",
  "v0.7.0-beta.3",
  "v0.7.0",
  "v0.8.0-beta.1",
  "dot5-unlock-test",
];

test("stable releases and the newest beta, newest first", () => {
  assert.deepEqual(pickVersions(TAGS), [
    "v0.8.0-beta.1",
    "v0.7.0",
    "v0.6.0",
    "v0.5.0",
    "v0.3.0",
  ]);
});

test("a beta drops off once its release is tagged", () => {
  assert.deepEqual(pickVersions([...TAGS, "v0.8.0"]).slice(0, 2), ["v0.8.0", "v0.7.0"]);
});

test("betas compare by number, not as text", () => {
  assert.deepEqual(pickVersions(["v0.9.0-beta.2", "v0.9.0-beta.10"]), ["v0.9.0-beta.10"]);
});

test("a withdrawn release is left out", () => {
  assert.deepEqual(pickVersions(TAGS, ["v0.8.0-beta.1", "v0.6.0"]), [
    "v0.7.0",
    "v0.5.0",
    "v0.3.0",
  ]);
});

test("no tags, no versions", () => {
  assert.deepEqual(pickVersions([]), []);
});

test("the release notes list the stable releases and the betas newer than them", () => {
  assert.deepEqual(releaseTags([...TAGS, "v0.8.0-beta.2"]), [
    "v0.8.0-beta.2",
    "v0.8.0-beta.1",
    "v0.7.0",
    "v0.6.0",
    "v0.5.0",
    "v0.3.0",
  ]);
});

test("a beta's notes go once a stable release is tagged, and come back if it is withdrawn", () => {
  assert.deepEqual(releaseTags([...TAGS, "v0.8.0"]).slice(0, 2), ["v0.8.0", "v0.7.0"]);
  assert.deepEqual(releaseTags(TAGS, ["v0.7.0"]).slice(0, 3), [
    "v0.8.0-beta.1",
    "v0.7.0-beta.3",
    "v0.6.0",
  ]);
});

test("without a stable release, every beta has notes", () => {
  assert.deepEqual(releaseTags(["v0.1.0-beta.1", "v0.1.0-beta.2"]), ["v0.1.0-beta.2", "v0.1.0-beta.1"]);
});

test("the default docs are the newest stable release, not a newer beta", () => {
  assert.equal(newestStable(pickVersions(TAGS)), "v0.7.0");
  assert.equal(newestStable(["v0.1.0-beta.1"]), null);
  assert.equal(newestStable([]), null);
});

test("the next docs are unreleased when the build is ahead of a tag", () => {
  assert.deepEqual(nextVersion("v0.8.0-beta.1-4-g5483358"), {
    label: "Next (unreleased)",
    ahead: "0.8.0-beta.1",
  });
  assert.deepEqual(nextVersion("v0.8.0-beta.1-dirty"), {
    label: "Next (unreleased)",
    ahead: "0.8.0-beta.1",
  });
});

test("the next docs carry the release when the build is on its tag", () => {
  assert.deepEqual(nextVersion("v0.8.0"), { label: "Next (0.8.0)", ahead: null });
});

test("outside git the next docs have no release", () => {
  assert.deepEqual(nextVersion("unknown"), { label: "Next (unreleased)", ahead: null });
});
