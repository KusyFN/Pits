<!-- A slider with a large readout, 0–100 unless told otherwise. While held,
     it shows its own value; it commits once, on release, and the satellite's
     state takes over again. -->
<script lang="ts">
  let {
    label,
    value,
    hint,
    disabled = false,
    min = 0,
    max = 100,
    step = 1,
    format = String,
    commit,
    preview,
  }: {
    label: string;
    value: number;
    hint?: string;
    disabled?: boolean;
    min?: number;
    max?: number;
    step?: number;
    /** The readout, and what a screen reader says, for a value. */
    format?: (v: number) => string;
    commit: (v: number) => Promise<unknown>;
    /** The value while it is held, then null once it is committed. */
    preview?: (v: number | null) => void;
  } = $props();

  let editing = $state<number | null>(null);
  const shown = $derived(editing ?? value);
  const pct = $derived(((shown - min) / (max - min)) * 100);
  // The label holds the <output> too, which is labelable: name the input.
  const id = `sl-${Math.random().toString(36).slice(2, 8)}`;

  $effect(() => preview?.(editing));
  let timer: ReturnType<typeof setTimeout> | undefined;

  // Arrow keys fire a change per press: send the value once they settle.
  function release() {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      if (editing === null) return;
      await commit(editing);
      editing = null;
    }, 350);
  }
</script>

<label class="pn-slider" for={id}>
  <span class="pn-slider-label">{label}</span>
  <output class="pn-slider-value" aria-hidden="true">{format(shown)}</output>
  <input
    {id}
    aria-describedby={hint ? `${id}-hint` : undefined}
    type="range"
    {min}
    {max}
    {step}
    value={shown}
    aria-valuetext={format(shown)}
    style:--pct="{pct}%"
    {disabled}
    oninput={(e) => (editing = Number(e.currentTarget.value))}
    onchange={release}
  />
  {#if hint}<span id="{id}-hint" class="pn-slider-hint">{hint}</span>{/if}
</label>
