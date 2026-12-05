// Reminders and alarms as the Reminders page words them (ADR 0047): the repeat
// the satellite stores, in words, and what each reminder waits for.
import { chars } from "./assistant.ts";

/** The days a repeat can name, Monday first, as the satellite stores them. */
export const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const;
const DAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/** What the form's repeat field chooses. */
export type RepeatKind = "once" | "daily" | "weekdays" | "weekends" | "days";

/** The repeat the satellite stores for a choice: "once", "daily", "weekdays",
 *  "weekends", or the chosen days in week order, such as "mon,wed,fri". With
 *  no day chosen the satellite would read the empty string as "once", so the
 *  form refuses that first (see `problem`). */
export function repeatValue(kind: RepeatKind, days: boolean[]): string {
  if (kind !== "days") return kind;
  return DAYS.filter((_, i) => days[i]).join(",");
}

/** A stored repeat in words, after "Every" or a time: "every day", "every
 *  weekday", "every Monday and Friday". */
export function repeatWords(repeat: string): string {
  if (repeat === "once") return "once";
  if (repeat === "daily") return "every day";
  if (repeat === "weekdays") return "every weekday";
  if (repeat === "weekends") return "every weekend day";
  const names = repeat.split(",").flatMap((day) => {
    const at = DAYS.indexOf(day as (typeof DAYS)[number]);
    return at < 0 ? [] : [DAY_NAMES[at]];
  });
  return `every ${listWords(names)}`;
}

/** "a", "a and b", "a, b and c". */
function listWords(items: string[]): string {
  if (items.length <= 1) return items.join("");
  return `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

/** When a reminder comes due, from its local time (`2026-12-05T18:00`) and
 *  repeat, in the satellite's zone: "Every day at 07:00", or for a one-off
 *  "Saturday, December 5 at 18:00". */
export function whenWords(at: string, repeat: string): string {
  const [date, time] = at.split("T");
  if (repeat !== "once") {
    const words = `${repeatWords(repeat)} at ${time}`;
    return words.charAt(0).toUpperCase() + words.slice(1);
  }
  const [year, month, day] = date.split("-").map(Number);
  const on = new Date(Date.UTC(year, month - 1, day)).toLocaleDateString(undefined, {
    weekday: "long",
    month: "long",
    day: "numeric",
    timeZone: "UTC",
  });
  return `${on} at ${time}`;
}

/** What a reminder waits for, as its row names it. */
export function stateWords(missed: boolean, standalone: boolean): string {
  // A missed one stays missed in Home Assistant mode: it shows that first.
  if (missed) return "Missed";
  if (!standalone) return "Waits for standalone mode";
  return missed ? "Missed" : "Waits";
}

/** Whose a reminder is: "Everyone", or the person's name. */
export function whoseWords(list: string, people: { id: string; name: string }[]): string {
  if (list === "everyone") return "Everyone";
  return people.find((p) => p.id === list)?.name ?? "A person who isn't on the list";
}

/** What the form holds, as it is typed. */
export type ReminderFields = {
  list: string;
  date: string;
  time: string;
  kind: RepeatKind;
  days: boolean[];
  text: string;
};

/** The sentence that stops the form from saving, or null when it can save. */
export function problem(fields: ReminderFields, maxCharacters: number): string | null {
  if (!fields.date || !fields.time) return "Choose a date and a time.";
  if (fields.kind === "days" && !fields.days.some(Boolean)) return "Choose at least one day.";
  if (chars(fields.text.trim()) > maxCharacters) return `Shorten the words to at most ${maxCharacters} characters.`;
  return null;
}

/** The request for an add (`id` empty) or an edit, from the form's fields.
 *  Empty words make an alarm. */
export function reminderRequest(fields: ReminderFields, id: string, revision: bigint) {
  return {
    id,
    revision,
    list: fields.list,
    at: `${fields.date}T${fields.time}`,
    repeat: repeatValue(fields.kind, fields.days),
    text: fields.text.trim(),
  };
}
