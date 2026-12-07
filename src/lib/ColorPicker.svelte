<script lang="ts">
  // Farbwahl für einen Kalender oder ein Adressbuch (Feature 29): feste
  // Palette plus „Automatisch“ (Farbe vom Server bzw. Vorschlag). Native
  // Optionsfelder: Pfeiltasten wechseln, Name per aria-label.
  import type { DavCollection } from "./api";
  import { COLOR_KEYS, COLOR_LABELS, collectionColor, isColorKey } from "./davcolors";

  let props: { collection: DavCollection; disabled?: boolean; onchange: (key: string | null) => void } = $props();

  const selected = $derived(isColorKey(props.collection.colorKey) ? props.collection.colorKey : "auto");
  const autoColor = $derived(collectionColor({ ...props.collection, colorKey: null }));
  const group = $derived(`farbe-${props.collection.id}`);
</script>

<div class="picker" role="radiogroup" aria-label={`Farbe für ${props.collection.name}`} data-testid="farbwahl">
  <label class="opt" title="Automatisch (vom Server bzw. Vorschlag)">
    <input
      type="radio"
      class="sr-only"
      name={group}
      value="auto"
      checked={selected === "auto"}
      disabled={props.disabled}
      aria-label="Automatisch"
      onchange={() => props.onchange(null)}
    />
    <span class="dot auto" style:--cal-color={autoColor} aria-hidden="true"></span>
  </label>
  {#each COLOR_KEYS as k (k)}
    <label class="opt" title={COLOR_LABELS[k]}>
      <input
        type="radio"
        class="sr-only"
        name={group}
        value={k}
        checked={selected === k}
        disabled={props.disabled}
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
  /* „Automatisch“: halb gefüllt mit der Ausgangsfarbe. */
  .dot.auto {
    background: linear-gradient(135deg, var(--cal-color) 50%, var(--bg-content) 50%);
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
  .opt:has(input:disabled) {
    cursor: default;
    opacity: 0.5;
  }
</style>
