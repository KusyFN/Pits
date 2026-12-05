<!-- The satellite as a drawing of its model (design/devices/), with the ring
     lit the way the device lights it. A model without a drawing gets the flat
     Ring. One still frame under reduced motion. -->
<script lang="ts">
  import { BOX_ASPECT, drawingFor } from "../../../design/devices/index.ts";
  import { STILL_MS, displayLevel, ringFrame, type Effect, type Frame } from "../../../design/ring.ts";
  import Ring from "./Ring.svelte";

  let {
    model,
    effect: shown,
    frame: given = null,
    width,
    label,
    halo = false,
  }: {
    model: string;
    effect: Effect;
    /** The ring as the satellite shows it (WatchRing); `effect` still picks the halo. */
    frame?: Frame | null;
    /** Width of the box in px, at the Dot's proportions; a taller model keeps its height and narrows. The flat Ring fallback takes the nearest ring size below. */
    width: number;
    label: string;
    /** Light the surface behind with the ring's colour. */
    halo?: boolean;
  } = $props();

  // `npm run dev` against a PC's pinnad (model ""): draw the Dot, which is
  // what the dashboard is designed around.
  const drawing = $derived(drawingFor(model || (import.meta.env.DEV ? "echo-dot-2" : "")));
  const drawn = $derived(drawing ? Math.min(width, Math.round((width / BOX_ASPECT) * drawing.aspect)) : width);
  const id = `dev${Math.random().toString(36).slice(2, 8)}`;
  // Built once per model; the effect below lights it.
  const svg = $derived(drawing?.svg(id) ?? "");
  const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
  const STATIC: ReadonlySet<Effect> = new Set(["idle", "muted", "timer", "baby-pilot", "baby-sending", "in-call"]);
  // The halo takes the state's UI colour; LED colours stay on the device.
  const HALO: Partial<Record<Effect, string>> = {
    listening: "--listening",
    thinking: "--thinking",
    speaking: "--speaking",
    muted: "--danger",
    error: "--danger",
    "baby-lost": "--danger",
    timer: "--timer",
    "timer-ringing": "--timer",
  };

  let root = $state<HTMLElement>();

  $effect(() => {
    const el = root;
    const e = shown;
    const fixed = given;
    const glow = drawing?.glow ?? 0.6;
    void svg;
    if (!el) return;
    const leds = [...el.querySelectorAll<SVGPathElement>("[data-led]")];
    const glows = [...el.querySelectorAll<SVGPathElement>("[data-glow]")];
    const started = performance.now();
    let raf = 0;
    const draw = () => {
      const frame = fixed ?? ringFrame(e, reduceMotion.matches ? (STILL_MS[e] ?? 0) : performance.now() - started);
      let sum = 0;
      frame.forEach((p, i) => {
        const stroke = p.c ? `rgb(${p.c.join(",")})` : "none";
        const o = p.c ? displayLevel(p.level) : 0;
        leds[i]?.setAttribute("stroke", stroke);
        leds[i]?.setAttribute("stroke-opacity", o.toFixed(3));
        glows[i]?.setAttribute("stroke", stroke);
        glows[i]?.setAttribute("stroke-opacity", (o * glow).toFixed(3));
        sum += o;
      });
      if (halo) {
        el.style.setProperty("--halo", `var(${HALO[e] ?? "--signal"})`);
        el.style.setProperty("--ring-a", (sum / frame.length).toFixed(3));
      }
      if (!fixed && !reduceMotion.matches && !STATIC.has(e)) raf = requestAnimationFrame(draw);
    };
    draw();
    return () => cancelAnimationFrame(raf);
  });
</script>

{#if drawing}
  <span
    bind:this={root}
    class="pn-drawing"
    class:has-halo={halo}
    style:width="{drawn}px"
    role="img"
    aria-label="{drawing.name}. {label}"
  >
    {@html svg}
  </span>
{:else}
  <Ring effect={shown} frame={given} size={width >= 176 ? 176 : width >= 64 ? 64 : 32} {label} />
{/if}
