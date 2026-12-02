<!-- The journal, newest at the bottom. The log fills the window (App.svelte) and
     is the only thing that scrolls; it follows the newest line while it is
     scrolled to the bottom. It opens with the newest lines and loads older ones
     as the reader scrolls up. Filter and Warnings and errors search the whole
     journal on the satellite. -->
<script lang="ts">
  import { tick, untrack } from "svelte";

  import type { GetUpdatesResponse, LogLine } from "../gen/pinna/v1/device_pb.ts";
  import { copyText } from "../lib/copy.ts";
  import { client, device, errorSentence } from "../lib/device.svelte.ts";
  import Icon from "../lib/Icon.svelte";
  import { issueUrl, logBlock, satelliteDetails } from "../lib/report.ts";
  import { toasts } from "../lib/toast.svelte.ts";
  import { wifi } from "../lib/wifi.svelte.ts";

  type Line = { key: number; cursor: string; day: string; time: string; level: string; message: string };
  /** What a search looks for: text in the level or message, and only warnings and errors. */
  type Filter = { text: string; problems: boolean };
  /**
   * The lines of the whole log, or of one search, oldest first. Older lines
   * load from `before`, the cursor of the oldest line read, until `done`.
   */
  type View = {
    filter: Filter;
    lines: Line[];
    before: string;
    done: boolean;
    loading: AbortController | null;
    error: string | null;
    /** The view follows the newest line. */
    follow: boolean;
    /** Where the reader left the whole log for a search. */
    top: number;
  };

  /** The lines a page asks for. */
  const PAGE = 200;
  /** The lines a view keeps while it follows the newest; scrolling up loads the rest again. */
  const MAX = 1000;
  /** How close to the bottom still counts as at the bottom, in pixels. */
  const SLACK = 24;
  /** How close to the top the next older page loads, in pixels. */
  const AHEAD = 800;

  const view = (filter: Filter): View => ({
    filter,
    lines: [],
    before: "",
    done: false,
    loading: null,
    error: null,
    follow: true,
    top: 0,
  });

  /** The whole log. Open an issue copies it, whatever the filter. */
  const all = $state(view({ text: "", problems: false }));
  /** The search, while Filter has text or Warnings and errors is on. */
  let found = $state<View | null>(null);
  const current = $derived(found ?? all);

  /** The stream of new lines failed, or the first page didn't load. */
  let error = $state<string | null>(null);
  let connected = $state(false);
  let onlyProblems = $state(false);
  let query = $state("");
  /** The log is longer than its box. */
  let scrollable = $state(false);
  let box = $state<HTMLElement>();
  let updates = $state<GetUpdatesResponse | null>(null);
  let key = 0;
  /** The first page of the whole log is in; until then it loads only from the stream's loop. */
  let ready = false;

  const two = (n: number) => String(n).padStart(2, "0");
  /** The local date, such as 2026-12-01. */
  const dayOf = (d: Date) => `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  const dayName = (day: string) =>
    new Date(`${day}T12:00`).toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
  function line(l: LogLine): Line {
    const d = new Date(Number(l.unixMs));
    return {
      key: key++,
      cursor: l.cursor,
      day: dayOf(d),
      time: d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" }),
      level: l.level,
      message: l.message,
    };
  }
  // A line from another day carries its date, so a search's lines say when.
  const text = (l: Line, today = dayOf(new Date())) =>
    `${l.day === today ? "" : `${l.day} `}${l.time} ${l.level.padEnd(5)} ${l.message}`;
  const texts = (lines: Line[]) => {
    const today = dayOf(new Date());
    return lines.map((l) => text(l, today));
  };

  // As pinnad matches a page (crates/pinnad/src/logs.rs), for the new lines.
  const matches = (l: Line, f: Filter) =>
    (!f.problems || l.level === "WARN" || l.level === "ERROR") &&
    (!f.text || `${l.level} ${l.message}`.toLowerCase().includes(f.text.toLowerCase()));

  /** A new line, at the bottom of the whole log and of a search it matches. */
  function add(l: Line) {
    for (const v of [all, found]) {
      if (!v || !matches(l, v.filter)) continue;
      v.lines.push(l);
      if (v.follow && v.lines.length > MAX) {
        v.lines.splice(0, v.lines.length - MAX);
        // An older page on its way would leave a gap above the lines kept.
        v.loading?.abort();
        v.loading = null;
        v.before = v.lines[0].cursor;
        v.done = false;
      }
    }
  }

  /** Loads the page above a view's oldest line, keeping what the reader sees in place. */
  async function older(v: View) {
    if (v.loading || v.done) return;
    const abort = new AbortController();
    v.loading = abort;
    v.error = null;
    try {
      const res = await client.listLogs(
        { before: v.before, limit: PAGE, query: v.filter.text, onlyProblems: v.filter.problems },
        { signal: abort.signal, timeoutMs: 15_000 },
      );
      if (abort.signal.aborted) return;
      // A first page can hold lines that the stream added while it loaded.
      const held = new Set(v.lines.map((l) => l.cursor));
      const page = res.lines.filter((l) => !held.has(l.cursor)).map(line);
      const shown = v === current && box ? box : null;
      const fromEnd = shown ? shown.scrollHeight - shown.scrollTop : 0;
      v.lines.unshift(...page);
      v.before = res.next;
      v.done = !res.next;
      v.loading = null;
      await tick();
      if (shown && v === current) {
        if (v.follow) toEnd();
        else place(shown.scrollHeight - fromEnd);
        scrollable = shown.scrollHeight > shown.clientHeight;
      }
      more();
    } catch (e) {
      if (abort.signal.aborted) return;
      v.error = errorSentence(e);
    } finally {
      if (v.loading === abort) v.loading = null;
    }
  }

  /**
   * Loads older lines while the top of the log is near: as the reader scrolls
   * up, and until the lines fill the box. A search that finds little reads on
   * through the journal this way.
   */
  function more() {
    const v = current;
    if (!box || v.loading || v.done || v.error || (v === all && !ready)) return;
    if (box.scrollTop < AHEAD) void older(v);
  }

  // Load the newest page, then follow the journal from its newest line while the
  // page is open. After a break, go on after the last line received.
  $effect(() => {
    const abort = new AbortController();
    // The loop reads and writes the views: they mustn't start it again.
    void untrack(async () => {
      let after: string | null = null;
      while (!abort.signal.aborted) {
        try {
          if (after === null) {
            await older(all);
            if (abort.signal.aborted) return;
            if (all.error) throw new Error(all.error);
            // With no line shown, from where the first page stopped reading.
            after = all.lines.at(-1)?.cursor ?? all.before;
            ready = true;
            void tick().then(more);
          }
          connected = true;
          error = null;
          for await (const res of client.watchLogs({ after }, { signal: abort.signal })) {
            if (!res.line) continue;
            if (res.line.cursor) after = res.line.cursor;
            add(line(res.line));
          }
        } catch (e) {
          if (abort.signal.aborted) return;
          error = all.error ?? errorSentence(e);
          all.error = null;
        }
        connected = false;
        await new Promise((r) => setTimeout(r, 3000));
      }
    });
    return () => {
      abort.abort();
      untrack(() => {
        all.loading?.abort();
        found?.loading?.abort();
      });
    };
  });

  // The running slot, for Open an issue; it changes only with a restart.
  // Without it the report says the slot is unknown.
  $effect(() => {
    client.getUpdates({}, { timeoutMs: 10_000 }).then(
      (u) => (updates = u),
      () => {},
    );
  });

  // Typing searches after a pause; the switch searches at once.
  $effect(() => {
    const f = { text: query.trim(), problems: onlyProblems };
    const typed = untrack(() => f.text !== current.filter.text);
    const timer = setTimeout(() => search(f), typed ? 300 : 0);
    return () => clearTimeout(timer);
  });

  /** Shows the whole log, or a new search from its newest match. */
  function search(f: Filter) {
    const was = current.filter;
    if (f.text === was.text && f.problems === was.problems) return;
    found?.loading?.abort();
    if (!found && box) all.top = box.scrollTop;
    found = f.text || f.problems ? view(f) : null;
    void tick().then(() => {
      if (!box) return;
      if (current.follow) toEnd();
      else place(current.top);
      scrollable = box.scrollHeight > box.clientHeight;
      more();
    });
  }

  const empty = $derived.by(() => {
    const v = current;
    if (v === all) return v.done ? "No log lines yet." : error ? "The log didn't load." : "Loading the log…";
    if (!v.done) return "Searching the log…";
    const what = v.filter.problems ? "No warnings or errors" : "No lines";
    return v.filter.text ? `${what} match “${v.filter.text}”.` : `${what}.`;
  });

  function atEnd(b: HTMLElement) {
    return b.scrollTop + b.clientHeight >= b.scrollHeight - SLACK;
  }

  // Where this page last put the log. A scroll event at that position isn't the
  // reader's: it reports the page's own move.
  let placed = -1;
  function place(top: number) {
    if (!box) return;
    box.scrollTop = top;
    placed = box.scrollTop;
  }
  const toEnd = () => box && place(box.scrollHeight);

  // Keep the newest line in view while following.
  $effect(() => {
    void current.lines.length;
    void current.lines.at(-1);
    tick().then(() => {
      if (!box) return;
      if (current.follow) toEnd();
      scrollable = box.scrollHeight > box.clientHeight;
    });
  });

  // A taller or narrower window moves the bottom: stay on it while following.
  $effect(() => {
    if (!box) return;
    const watch = new ResizeObserver(() => {
      if (current.follow) toEnd();
      if (box) scrollable = box.scrollHeight > box.clientHeight;
      more();
    });
    watch.observe(box);
    // The web fonts rewrap the lines without resizing the box: on a phone the
    // newest line was left half below the bottom after a reload.
    void document.fonts?.ready.then(() => {
      if (current.follow) toEnd();
    });
    return () => watch.disconnect();
  });

  function scrolled() {
    if (!box) return;
    if (box.scrollTop !== placed) {
      placed = -1;
      const end = atEnd(box);
      if (current.follow !== end) current.follow = end;
    }
    more();
  }

  function newest() {
    current.follow = true;
    toEnd();
    // The button goes away: keep the keyboard on the log, not on the page.
    box?.focus();
  }

  function retry() {
    current.error = null;
    void older(current);
  }

  const count = (n: number) => `${n} ${n === 1 ? "line" : "lines"}`;

  async function copy() {
    const lines = current.lines;
    if (await copyText(texts(lines).join("\n"))) toasts.show(`Copied ${count(lines.length)}`);
    else toasts.show("This browser didn't copy the lines. Select Download instead.", "danger");
  }

  // Open an issue: the form's link carries the satellite's details, and the
  // log, too long for a link, goes to the clipboard. The notice stays on this
  // page, which the owner comes back to when the clipboard lost the log (a
  // GitHub sign-in can replace it) or the browser didn't copy it.
  type Handed = { state: "copying" | "copied" | "failed" | "empty"; markdown: string; kept: number; total: number };
  let handed = $state<Handed | null>(null);
  const loading = $derived(!all.lines.length && !error);
  const issueHref = $derived(device.status ? issueUrl(satelliteDetails(device.status, updates)) : undefined);

  // Every line the page holds, whatever the filter: the reader of the issue
  // needs the context.
  function block(): Omit<Handed, "state"> {
    const names = [...(wifi.saved ?? []).map((w) => w.ssid), wifi.trial?.ssid, wifi.last?.ssid, wifi.lost];
    const { markdown, kept } = logBlock(texts(all.lines), {
      wifi: names.filter((n): n is string => !!n),
      ownMac: device.status?.mac,
    });
    return { markdown, kept, total: all.lines.length };
  }

  async function handOver() {
    const b = block();
    if (!b.markdown) return void (handed = { ...b, state: "empty" });
    const again = handed?.state === "copied";
    handed = { ...b, state: "copying" };
    handed = { ...b, state: (await copyText(b.markdown)) ? "copied" : "failed" };
    if (again && handed.state === "copied") toasts.show("Copied the log again");
  }

  function openIssue(e: MouseEvent) {
    if (!device.status) return void e.preventDefault();
    // The details' time is when the log was copied: now.
    (e.currentTarget as HTMLAnchorElement).href = issueUrl(satelliteDetails(device.status, updates));
    void handOver();
  }

  function download() {
    const blob = new Blob([texts(current.lines).join("\n") + "\n"], { type: "text/plain" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    // Local time, as the lines show it.
    const d = new Date();
    const p = (n: number) => String(n).padStart(2, "0");
    const stamp = `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}`;
    a.href = url;
    a.download = `${device.status?.name || "pinna"}-log-${stamp}.txt`;
    a.click();
    URL.revokeObjectURL(url);
  }
</script>

<div class="tools">
  <div class="pn-segmented show" role="group" aria-label="Show">
    <button type="button" aria-pressed={!onlyProblems} onclick={() => (onlyProblems = false)}>All</button>
    <button type="button" aria-pressed={onlyProblems} onclick={() => (onlyProblems = true)}>Warnings and errors</button>
  </div>
  <input
    class="pn-input filter"
    type="search"
    placeholder="Search"
    aria-label="Search the log"
    autocomplete="off"
    spellcheck="false"
    bind:value={query}
  />
  <div class="files">
    <button
      class="pn-btn pn-btn-icon"
      type="button"
      aria-label="Copy"
      title="Copy the lines shown"
      disabled={!current.lines.length}
      onclick={copy}
    >
      <Icon name="copy" />
    </button>
    <button
      class="pn-btn pn-btn-icon"
      type="button"
      aria-label="Download"
      title="Download the lines shown as a text file"
      disabled={!current.lines.length}
      onclick={download}
    >
      <Icon name="download" />
    </button>
  </div>
  {#if loading || !issueHref}
    <button class="pn-btn issue" type="button" disabled>Open an issue</button>
  {:else}
    <a
      class="pn-btn issue"
      href={issueHref}
      target="_blank"
      rel="noreferrer"
      title="Opens the issue form on GitHub and copies the log"
      onclick={openIssue}
      >Open an issue<Icon name="external" /><span class="sr">(opens in a new tab)</span></a
    >
  {/if}
</div>

{#if handed}
  <div class="pn-notice" data-tone={handed.state === "failed" ? "caution" : undefined} role="status">
    <Icon name={handed.state === "failed" ? "alert" : "info"} class="pn-icon pn-notice-icon" />
    <div class="pn-notice-body">
      {#if handed.state === "empty"}
        <p class="pn-notice-title">No log to copy</p>
        <p>
          {error ? "The log didn't load, so" : "The page has no log lines, so"} there's nothing to copy. Say in the issue
          what you see.
        </p>
      {:else if handed.state === "failed"}
        <p class="pn-notice-title">This browser didn't copy the log</p>
        <p>
          Select the text below, copy it, and paste it into <strong>Log</strong> in the issue. Read it first: issues are
          public.
        </p>
        <textarea
          class="pn-input handed"
          readonly
          rows="3"
          aria-label="The log for the issue"
          onfocus={(e) => e.currentTarget.select()}>{handed.markdown}</textarea
        >
      {:else}
        <p class="pn-notice-title">{handed.state === "copied" ? "The log is on your clipboard" : "Copying the log…"}</p>
        <p>
          Paste it into <strong>Log</strong> in the issue, and read it first: issues are public. IP and MAC addresses and
          Wi-Fi names are left out.{#if handed.kept < handed.total}
            It holds the newest {handed.kept.toLocaleString("en-US")} of {handed.total.toLocaleString("en-US")} lines.{/if}
        </p>
      {/if}
      <div class="notice-actions">
        {#if handed.state === "copied" || handed.state === "copying"}
          <button class="pn-btn pn-btn-sm" type="button" disabled={handed.state === "copying"} onclick={handOver}>
            <Icon name="copy" />Copy the log again
          </button>
        {/if}
        <button class="pn-btn pn-btn-sm pn-btn-quiet" type="button" onclick={() => (handed = null)}>Done</button>
      </div>
    </div>
  </div>
{/if}

{#if error && !connected}
  <p class="pn-field-error" role="alert"><Icon name="alert" />{error} Trying again…</p>
{/if}

<div class="frame">
  <!-- Focusable so the keyboard can scroll it (a scrollable region must be reachable). -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="log" bind:this={box} onscroll={scrolled} tabindex="0" role="log" aria-label="Log lines">
    {#if current.error}
      <div class="older">
        <p class="pn-field-error" role="alert"><Icon name="alert" />{current.error}</p>
        <button class="pn-btn pn-btn-sm" type="button" onclick={retry}>Try again</button>
      </div>
    {:else if current.lines.length && (current.loading || current.done)}
      <p class="older">
        {#if current.loading}{current === all ? "Loading older lines…" : "Searching older lines…"}
        {:else}{current === all ? "The log starts here." : "Searched the whole log."}{/if}
      </p>
    {/if}
    {#each current.lines as l, i (l.key)}
      <!-- The date heads each day's lines; today's only below an earlier day. -->
      {#if i ? l.day !== current.lines[i - 1].day : l.day !== dayOf(new Date())}
        <p class="day">{dayName(l.day)}</p>
      {/if}
      <!-- Most lines are INFO: only the others name their level. -->
      <div class="line" data-level={l.level}>
        <span class="time">{l.time}</span>
        <span class="msg"
          >{#if l.level !== "INFO"}<span class="level">{l.level}</span>{" "}{/if}{l.message}</span
        >
      </div>
    {:else}
      {#if !current.error}<p class="empty">{empty}</p>{/if}
    {/each}
  </div>
  {#if !current.follow && scrollable}
    <button class="pn-btn pn-btn-sm newest" type="button" onclick={newest}>
      <Icon name="chevron-down" />Newest
    </button>
  {/if}
</div>

<style>
  .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }
  .filter {
    flex: 1 1 12rem;
    width: auto;
  }
  .files {
    display: flex;
    gap: var(--space-2);
  }
  .notice-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .handed {
    margin-top: var(--space-2);
    height: auto;
    padding: var(--space-2) var(--space-3);
    font-family: var(--font-mono);
    font-size: 13px;
    line-height: 20px;
    resize: vertical;
  }
  /* On a phone, two rows: what to show and the files, then the filter and the issue. */
  @media (max-width: 600px) {
    .files {
      order: 1;
      margin-left: auto;
    }
    .filter {
      order: 2;
      flex-basis: 8rem;
    }
    .issue {
      order: 3;
    }
  }
  /* The rest of the window, down to its bottom edge (or the tab bar). */
  .frame {
    position: relative;
    flex: 1 1 0;
    min-height: 12rem;
    display: flex;
  }
  .log {
    flex: 1;
    min-width: 0;
    overflow: auto;
    padding: var(--space-2) 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    font-family: var(--font-mono);
    font-size: 13px;
    line-height: 20px;
    font-variant-numeric: tabular-nums;
  }
  .log:focus-visible {
    outline: none;
    box-shadow: var(--focus-ring);
  }
  /* In the corner, clear of the toasts at the bottom centre. */
  .newest {
    position: absolute;
    right: var(--space-4);
    bottom: var(--space-4);
    box-shadow: var(--shadow-pop);
  }
  .line {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--space-4);
    padding: 1px var(--space-4);
  }
  .line:hover {
    background: var(--surface-sunken);
  }
  .time {
    color: var(--ink-muted);
  }
  .line[data-level="WARN"] {
    background: color-mix(in srgb, var(--caution-soft) 70%, transparent);
    box-shadow: inset 3px 0 0 var(--caution);
  }
  .line[data-level="ERROR"] {
    background: color-mix(in srgb, var(--danger-soft) 70%, transparent);
    box-shadow: inset 3px 0 0 var(--danger);
  }
  .level {
    margin-right: 2px;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.04em;
  }
  .line[data-level="WARN"] .level {
    color: var(--caution);
  }
  .line[data-level="ERROR"] .level {
    color: var(--danger);
  }
  .msg {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .older,
  .day {
    margin: 0;
    padding: 0 var(--space-4);
    color: var(--ink-muted);
    font-family: var(--font-text);
  }
  .older .pn-field-error {
    margin: 0;
  }
  .older {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding-bottom: var(--space-2);
  }
  .day {
    padding-top: var(--space-2);
    font-weight: 600;
  }
  .empty {
    margin: 0;
    padding: 0 var(--space-4);
    overflow-wrap: anywhere;
    color: var(--ink-muted);
    font-family: var(--font-text);
  }
  @media (max-width: 600px) {
    .line {
      grid-template-columns: minmax(0, 1fr);
    }
    .time {
      display: none;
    }
  }
</style>
