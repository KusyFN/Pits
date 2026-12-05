// The reminders and alarms the satellite keeps, as the Reminders page sees them:
// AssistantService's list and its edits (ADR 0047). After every change the list
// is read again, since the satellite may have changed a reminder itself.
import type { MessageInitShape } from "@bufbuild/protobuf";
import { Code, ConnectError, createClient } from "@connectrpc/connect";
import { createConnectTransport } from "@connectrpc/connect-web";

import {
  AssistantService,
  type GetRemindersResponse,
  type SetReminderRequestSchema,
} from "../gen/pinna/v1/assistant_pb.ts";
import { errorSentence } from "./device.svelte.ts";
import { CHANGED_ELSEWHERE } from "./people.svelte.ts";

const client = createClient(AssistantService, createConnectTransport({ baseUrl: location.origin }));

class Reminders {
  /** The list as the satellite last answered it; null until it has. */
  view = $state.raw<GetRemindersResponse | null>(null);
  /** Why the list couldn't be read, while it can't. */
  error = $state<string | null>(null);
  busy = $state(false);

  async load() {
    try {
      this.view = await client.getReminders({});
      this.error = null;
    } catch (e) {
      this.error = errorSentence(e);
    }
  }

  /** Add a reminder (`id` empty) or change one, on the revision it started from.
   *  Resolves to the sentence that refused it, for the form to show, or null. */
  async set(edit: MessageInitShape<typeof SetReminderRequestSchema>): Promise<string | null> {
    return this.#run(() => client.setReminder(edit));
  }

  remove(id: string): Promise<string | null> {
    return this.#run(() => client.deleteReminder({ id }));
  }

  async #run(run: () => Promise<unknown>): Promise<string | null> {
    this.busy = true;
    try {
      await run();
      await this.load();
      return null;
    } catch (e) {
      // Made on a revision that changed meanwhile: show the current one, as notes do.
      if (ConnectError.from(e).code === Code.Aborted) {
        await this.load();
        return CHANGED_ELSEWHERE;
      }
      void this.load();
      return errorSentence(e);
    } finally {
      this.busy = false;
    }
  }
}

export const reminders = new Reminders();
