// Screenshots of the dashboard for the website, taken from the mock backend
// (`npm run dev:mock`), so they show made-up data and no one's satellite.
// `npm run screenshots` (or `just screenshots`) starts the mock dashboard,
// opens each page in headless Chromium, light and dark, at a laptop's and a
// phone's width, and writes build/screenshots/<name>-<theme>.webp and
// <name>-phone-<theme>.webp. Run it again when a page in the list changes.
// The images aren't kept in git: `just screenshots-upload` puts them on
// static.iodev.org, where the website links to them.
//
// It drives the browser over the DevTools protocol, with Node's own WebSocket,
// so it needs Chromium or Chrome and no npm package: CHROME names the binary,
// otherwise the first of BROWSERS on PATH.

import { spawn } from "node:child_process";
import {
  accessSync,
  constants,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const DASHBOARD = fileURLToPath(new URL("..", import.meta.url));
const OUT = fileURLToPath(new URL("../../build/screenshots/", import.meta.url));

/** The pages the website shows, by file name and dashboard route. */
const SHOTS = [
  { name: "overview", route: "/" },
  { name: "wake-word", route: "/voice/wake-word" },
  { name: "people", route: "/voice/people" },
  { name: "assistant-services", route: "/assistant/services" },
  { name: "media-sources", route: "/voice/media-sources" },
  { name: "satellite-group", route: "/assistant/group" },
  { name: "updates", route: "/system/updates" },
];
const THEMES = ["light", "dark"] as const;

// Both at twice the pixels, for sharp text on high-density screens.
const VIEWPORTS = [
  // A laptop window.
  { suffix: "", width: 1280, height: 800, deviceScaleFactor: 2, mobile: false },
  // A phone, where the dashboard has its phone layout. Shorter than a whole
  // phone screen, so that a page shows it with room around it.
  {
    suffix: "-phone",
    width: 390,
    height: 700,
    deviceScaleFactor: 2,
    mobile: true,
  },
];
// Time for the pages' first status and their transitions after the load event.
const SETTLE_MS = 1500;

const BROWSERS = [
  "chromium",
  "chromium-browser",
  "google-chrome",
  "google-chrome-stable",
  "chrome",
];

function findBrowser(): string {
  if (process.env.CHROME) return process.env.CHROME;
  for (const dir of (process.env.PATH ?? "").split(path.delimiter)) {
    for (const name of BROWSERS) {
      const file = path.join(dir, name);
      try {
        accessSync(file, constants.X_OK);
        return file;
      } catch {
        // Not here.
      }
    }
  }
  throw new Error(
    `chromium not found: install Chromium or Chrome, or set CHROME to its binary (looked for ${BROWSERS.join(", ")})`,
  );
}

type Pending = {
  method: string;
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
};

/** One DevTools protocol connection: commands, and events awaited once. */
class Cdp {
  #ws: WebSocket;
  #next = 0;
  #pending = new Map<number, Pending>();
  #waiting = new Map<string, ((params: unknown) => void)[]>();

  constructor(ws: WebSocket) {
    this.#ws = ws;
    ws.onmessage = (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id !== undefined) {
        const call = this.#pending.get(msg.id);
        this.#pending.delete(msg.id);
        if (msg.error)
          call?.reject(new Error(`${call.method}: ${msg.error.message}`));
        else call?.resolve(msg.result);
      } else {
        for (const resolve of this.#waiting.get(msg.method)?.splice(0) ?? [])
          resolve(msg.params);
      }
    };
  }

  static async connect(url: string): Promise<Cdp> {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => {
      ws.onopen = resolve;
      ws.onerror = () =>
        reject(new Error(`cannot connect to the browser at ${url}`));
    });
    return new Cdp(ws);
  }

  send<T = unknown>(method: string, params: object = {}): Promise<T> {
    const id = ++this.#next;
    this.#ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) =>
      this.#pending.set(id, {
        method,
        resolve: resolve as (result: unknown) => void,
        reject,
      }),
    );
  }

  once(event: string): Promise<unknown> {
    return new Promise((resolve) => {
      const list = this.#waiting.get(event) ?? [];
      list.push(resolve);
      this.#waiting.set(event, list);
    });
  }

  close() {
    this.#ws.close();
  }
}

/** Start the browser and return the DevTools address it prints. */
function launch(binary: string, profile: string) {
  const browser = spawn(
    binary,
    [
      "--headless",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--hide-scrollbars",
      "--mute-audio",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  const endpoint = new Promise<string>((resolve, reject) => {
    let log = "";
    browser.stderr.on("data", (chunk: Buffer) => {
      log += chunk.toString();
      const m = /DevTools listening on (ws:\/\/\S+)/.exec(log);
      if (m) resolve(m[1]);
    });
    browser.on("exit", (code) =>
      reject(
        new Error(`${binary} exited (${code}) before it listened:\n${log}`),
      ),
    );
  });
  // Awaited in main(); this only keeps a failure there from also being unhandled.
  endpoint.catch(() => {});
  return { browser, endpoint };
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function main() {
  const binary = findBrowser();
  const server = await createServer({
    root: DASHBOARD,
    mode: "mock",
    logLevel: "warn",
    server: { port: 5199, strictPort: false },
  });
  const profile = mkdtempSync(path.join(tmpdir(), "pinna-screenshots-"));
  const { browser, endpoint } = launch(binary, profile);
  let cdp: Cdp | undefined;
  try {
    await server.listen();
    const base = server.resolvedUrls?.local[0];
    if (!base) throw new Error("the mock dashboard has no local address");

    const devtools = new URL(await endpoint);
    const targets: { type: string; webSocketDebuggerUrl: string }[] = await (
      await fetch(`http://${devtools.host}/json/list`)
    ).json();
    const page = targets.find((t) => t.type === "page");
    if (!page) throw new Error("the browser has no page to drive");
    cdp = await Cdp.connect(page.webSocketDebuggerUrl);

    await cdp.send("Page.enable");
    // A headless page is hidden until brought to the front, and the dashboard
    // doesn't poll for a hidden tab: the Wi-Fi tile would stay empty.
    await cdp.send("Page.bringToFront");
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: true });
    mkdirSync(OUT, { recursive: true });

    for (const { suffix, ...viewport } of VIEWPORTS) {
      await cdp.send("Emulation.setDeviceMetricsOverride", viewport);
      for (const theme of THEMES) {
        // The dashboard follows the system theme until someone picks one.
        await cdp.send("Emulation.setEmulatedMedia", {
          features: [{ name: "prefers-color-scheme", value: theme }],
        });
        for (const shot of SHOTS) {
          // Through a blank page, so that each route loads as a new document.
          for (const url of ["about:blank", `${base}#${shot.route}`]) {
            const loaded = cdp.once("Page.loadEventFired");
            // A failed load still fires the load event, on Chromium's error
            // page, which would be saved as the screenshot.
            const { errorText } = await cdp.send<{ errorText?: string }>(
              "Page.navigate",
              { url },
            );
            if (errorText) throw new Error(`${url} didn't load: ${errorText}`);
            await loaded;
          }
          await cdp.send("Runtime.evaluate", {
            expression: "document.fonts.ready",
            awaitPromise: true,
          });
          await sleep(SETTLE_MS);
          const { data } = await cdp.send<{ data: string }>(
            "Page.captureScreenshot",
            {
              format: "webp",
              quality: 90,
            },
          );
          const file = path.join(OUT, `${shot.name}${suffix}-${theme}.webp`);
          writeFileSync(file, Buffer.from(data, "base64"));
          console.log(path.relative(process.cwd(), file));
        }
      }
    }
  } finally {
    cdp?.close();
    // The profile is removed only once the browser has stopped writing to it.
    if (browser.exitCode === null) {
      const exited = new Promise((resolve) => browser.once("exit", resolve));
      browser.kill();
      await exited;
    }
    await server.close();
    rmSync(profile, { recursive: true, force: true });
  }
}

await main();
