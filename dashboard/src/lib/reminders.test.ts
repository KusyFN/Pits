import assert from "node:assert/strict";
import { test } from "node:test";

import { problem, repeatValue, repeatWords, reminderRequest, type ReminderFields, stateWords, whenWords, whoseWords } from "./reminders.ts";

const days = (...on: number[]) => Array.from({ length: 7 }, (_, i) => on.includes(i));

test("a repeat is stored in the satellite's words, days in week order", () => {
  assert.equal(repeatValue("once", []), "once");
  assert.equal(repeatValue("daily", []), "daily");
  assert.equal(repeatValue("weekdays", []), "weekdays");
  assert.equal(repeatValue("weekends", []), "weekends");
  assert.equal(repeatValue("days", days(4, 2, 0)), "mon,wed,fri");
  assert.equal(repeatValue("days", days()), "");
});

test("a repeat reads in words after a time", () => {
  assert.equal(whenWords("2026-12-07T07:00", "weekdays"), "Every weekday at 07:00");
  assert.equal(whenWords("2026-12-07T07:00", "daily"), "Every day at 07:00");
  assert.equal(whenWords("2026-12-07T07:00", "weekends"), "Every weekend day at 07:00");
  assert.equal(whenWords("2026-12-07T07:00", "mon,fri"), "Every Monday and Friday at 07:00");
  assert.equal(repeatWords("mon,wed,fri"), "every Monday, Wednesday and Friday");
  assert.equal(repeatWords("mon"), "every Monday");
});

test("a one-off reads as its day and time", () => {
  const words = whenWords("2026-12-05T18:00", "once");
  // The day's name depends on the browser's language; the day and the time are there.
  assert.match(words, /5/);
  assert.match(words, /at 18:00$/);
});

test("each reminder names what it waits for", () => {
  assert.equal(stateWords(false, true), "Waits");
  assert.equal(stateWords(true, true), "Missed");
  assert.equal(stateWords(false, false), "Waits for standalone mode");
  assert.equal(stateWords(true, false), "Missed");
  assert.equal(whoseWords("everyone", []), "Everyone");
  assert.equal(whoseWords("p1", [{ id: "p1", name: "Anna" }]), "Anna");
});

const fields = (over: Partial<ReminderFields> = {}): ReminderFields => ({
  list: "everyone",
  date: "2026-12-05",
  time: "18:00",
  kind: "once",
  days: days(),
  text: "  call the plumber  ",
  ...over,
});

test("the form saves only with a date, a time, a day and words within the limit", () => {
  assert.equal(problem(fields(), 200), null);
  assert.equal(problem(fields({ date: "" }), 200), "Choose a date and a time.");
  assert.equal(problem(fields({ kind: "days" }), 200), "Choose at least one day.");
  assert.equal(problem(fields({ text: "x".repeat(201) }), 200), "Shorten the words to at most 200 characters.");
  assert.equal(problem(fields({ text: "" }), 200), null);
});

test("a request carries the local time, the stored repeat and trimmed words", () => {
  const edit = reminderRequest(fields({ kind: "days", days: days(0, 2) }), "r3", 4n);
  assert.deepEqual(edit, {
    id: "r3",
    revision: 4n,
    list: "everyone",
    at: "2026-12-05T18:00",
    repeat: "mon,wed",
    text: "call the plumber",
  });
  // Empty words make an alarm.
  assert.equal(reminderRequest(fields({ text: "  " }), "", 0n).text, "");
});
