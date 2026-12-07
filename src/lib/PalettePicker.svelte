<script lang="ts">
  // Farbwahl aus der festen Palette (Labels): „Keine“ plus acht Farben.
  // Native Optionsfelder; Pfeiltasten wechseln, Name per aria-label.
  import { COLOR_KEYS, COLOR_LABELS, isColorKey } from "./davcolors";

  let props: { label: string; group: string; value: string | null | undefined; onchange: (key: string | null) => void } =
    $props();
  const selected = $derived(isColorKey(props.value) ? props.value : "none");
</script>

<div class="picker" role="radiogroup" aria-label={props.label} data-testid="palette">
  <label class="opt" title="Keine Farbe">
    <input
      type="radio"
      class="sr-only"
      name={props.group}
      value="none"
      checked={selected === "none"}
      aria-label="Keine Farbe"
      onchange={() => props.onchange(null)}
    />
    <span class="dot none" aria-hidden="true"></span>
  </label>
  {#each COLOR_KEYS as k (k)}
    <label class="opt" title={COLOR_LABELS[k]}>
      <input
        type="radio"
        class="sr-only"
        name={props.group}
        value={k}
        checked={selected === k}
        aria-label={COLOR_LABELS[k]}
        onchange={() => props.onchange(k)}
      />
      <span class="dot" style:--cal-color={`var(--cal-${k})`} aria-hidden="true"></span>
    </label>
  {/each}
</div>

<style>
  .picker {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    flex-wrap: wrap;
  }
  .opt {
    display: inline-flex;
    padding: 2px;
    border-radius: 50%;
    cursor: pointer;
  }
  .dot {
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--cal-color);
    box-shadow: 0 0 0 1px var(--line-strong);
  }
  /* „Keine“: leerer Kreis mit Schrägstrich. */
  .dot.none {
    background: linear-gradient(135deg, transparent 45%, var(--text-2) 45% 55%, transparent 55%), var(--bg-content);
  }
  .opt:has(input:checked) .dot {
    box-shadow:
      0 0 0 2px var(--bg-content),
      0 0 0 4px var(--text);
  }
  .opt:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
</style>
