// ChatGPT Dots's calls (ADR 0050): reads the settings and the state while the
// page shows, every 2 seconds, and sends the changes, the check and the call
// buttons. The token goes out in SetDots and never comes back.
import { Code, ConnectError, createClient } from "@connectrpc/connect";
import { createConnectTransport } from "@connectrpc/connect-web";

import {
  DotsService,
  type DotsSettings,
  type DotsStatus,
  type SetDotsRequest,
  type TestDotsResponse,
} from "../gen/pinna/v1/dots_pb.ts";
import { errorSentence } from "./device.svelte.ts";
import { toasts } from "./toast.svelte.ts";

const client = createClient(DotsService, createConnectTransport({ baseUrl: location.origin }));

const POLL_MS = 2_000;
// The check connects first when the link is down; the satellite gives it 20 s.
const TEST_TIMEOUT_MS = 25_000;

export type DotsEdit = Omit<SetDotsRequest, "$typeName" | "$unknown" | "revision">;

class Dots {
  settings = $state<DotsSettings | null>(null);
  status = $state<DotsStatus | null>(null);
  /** Why the last read failed; null after a good one. */
  loadError = $state<string | null>(null);
  /** The call that runs: the buttons wait for it. */
  running = $state<"save" | "test" | "start" | "end" | null>(null);
  /** The last check's answer, until the next check or a change. */
  lastTest = $state<TestDotsResponse | null>(null);

  async load() {
    try {
      const r = await client.getDots({});
      this.settings = r.settings ?? null;
      this.status = r.status ?? null;
      this.loadError = null;
    } catch (e) {
      this.loadError = errorSentence(e);
    }
  }

  /** Reads now and every 2 s until the returned function runs. */
  watch(): () => void {
    void this.load();
    const timer = setInterval(() => void this.load(), POLL_MS);
    return () => clearInterval(timer);
  }

  /** Saves `edit`; returns the refusal's sentence, or null when saved. */
  async save(edit: DotsEdit): Promise<string | null> {
    if (this.running || !this.settings) return null;
    this.running = "save";
    this.lastTest = null;
    try {
      const r = await client.setDots({ ...edit, revision: this.settings.revision });
      this.settings = r.settings ?? null;
      this.status = r.status ?? null;
      toasts.show("Saved");
      return null;
    } catch (e) {
      if (ConnectError.from(e).code === Code.Aborted) void this.load();
      return errorSentence(e);
    } finally {
      this.running = null;
    }
  }

  async test() {
    if (this.running) return;
    this.running = "test";
    try {
      this.lastTest = await client.testDots({}, { timeoutMs: TEST_TIMEOUT_MS });
    } catch (e) {
      toasts.show(errorSentence(e));
    } finally {
      this.running = null;
      void this.load();
    }
  }

  async #call(kind: "start" | "end") {
    if (this.running) return;
    this.running = kind;
    try {
      const r = kind === "start" ? await client.startDotsCall({}) : await client.endDotsCall({});
      this.status = r.status ?? this.status;
    } catch (e) {
      toasts.show(errorSentence(e));
    } finally {
      this.running = null;
    }
  }

  start() {
    return this.#call("start");
  }

  end() {
    return this.#call("end");
  }
}

export const dots = new Dots();
