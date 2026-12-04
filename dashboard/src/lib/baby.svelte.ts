// The baby monitor's calls (ADR 0046): turning off, and playing and stopping a
// room. What the page shows comes from Status and the group's view; this sends
// the calls and keeps the one refusal the page shows.
import { createClient } from "@connectrpc/connect";
import { createConnectTransport } from "@connectrpc/connect-web";

import { AssistantService } from "../gen/pinna/v1/assistant_pb.ts";
import type { BabyMonitorMode } from "../gen/pinna/v1/device_pb.ts";
import { errorSentence } from "./device.svelte.ts";
import { satelliteGroup as group } from "./group.svelte.ts";
import { toasts } from "./toast.svelte.ts";

const client = createClient(
  AssistantService,
  createConnectTransport({ baseUrl: location.origin }),
);

// A call answers when the member does; past this, the member isn't answering.
const CALL_TIMEOUT_MS = 30_000;

class BabyMonitor {
  /** The call that runs, by its key: the page waits for its answer. */
  running = $state<string | null>(null);
  /** The last call refused, by its key, until the next call or `forget`. */
  refused = $state<{ key: string; sentence: string } | null>(null);

  /** The owner changed what a call would do: an old refusal no longer applies. */
  forget() {
    this.refused = null;
  }

  async #call(key: string, run: () => Promise<unknown>, done: string) {
    if (this.running) return;
    this.running = key;
    this.refused = null;
    try {
      await run();
      toasts.show(done);
    } catch (e) {
      this.refused = { key, sentence: errorSentence(e) };
    } finally {
      this.running = null;
      void group.load();
    }
  }

  /** Turn this satellite's baby monitor off (an empty MAC), or a member's. */
  turnOff(mac: string, name: string) {
    return this.#call(
      mac ? `off:${mac}` : "off",
      () => client.turnOffBabyMonitor({ mac }, { timeoutMs: CALL_TIMEOUT_MS }),
      mac ? `The baby monitor on ${name} is off` : "The baby monitor is off",
    );
  }

  /** Play a member's room on this satellite, in place of the one it plays now. */
  play(mac: string, name: string, mode: BabyMonitorMode) {
    return this.#call(
      "play",
      () =>
        client.playBabyMonitor({ mac, mode }, { timeoutMs: CALL_TIMEOUT_MS }),
      `Playing ${name}`,
    );
  }

  stop(name: string) {
    return this.#call(
      "stop",
      () => client.stopPlayingBabyMonitor({}, { timeoutMs: CALL_TIMEOUT_MS }),
      `Stopped playing ${name}`,
    );
  }
}

export const babyMonitor = new BabyMonitor();
