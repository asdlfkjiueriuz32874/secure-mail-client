<script lang="ts">
  // Zieh-Griff zwischen zwei Spalten.
  // - Maus/Stift: Live-Änderung während des Ziehens (ohne Übergang), Speichern am Ende.
  // - Tastatur: ←/→ ändern um 16 px (mit Umschalt 64 px), Pos1/Ende = Min/Max.
  // - Doppelklick oder Eingabe: Standardbreite.
  let {
    value,
    min,
    max,
    defaultValue,
    label = "Breite der Nachrichtenliste",
    onchange,
  }: {
    value: number;
    min: number;
    max: number;
    defaultValue: number;
    label?: string;
    /** `commit`: Ende des Ziehens bzw. Tastatureingabe – dann speichern. */
    onchange: (value: number, commit: boolean) => void;
  } = $props();

  let dragging = $state(false);
  let startX = 0;
  let startValue = 0;
  let frame = 0;
  let pending = 0;

  const clamp = (v: number) => Math.round(Math.min(max, Math.max(min, v)));

  function down(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    dragging = true;
    startX = e.clientX;
    startValue = value;
    (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!dragging) return;
    pending = clamp(startValue + (e.clientX - startX));
    if (!frame) {
      frame = requestAnimationFrame(() => {
        frame = 0;
        onchange(pending, false);
      });
    }
  }

  function up(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    (e.currentTarget as HTMLElement).releasePointerCapture?.(e.pointerId);
    onchange(clamp(startValue + (e.clientX - startX)), true);
  }

  function key(e: KeyboardEvent) {
    const step = e.shiftKey ? 64 : 16;
    let next: number | null = null;
    if (e.key === "ArrowLeft") next = value - step;
    else if (e.key === "ArrowRight") next = value + step;
    else if (e.key === "Home") next = min;
    else if (e.key === "End") next = max;
    else if (e.key === "Enter") next = defaultValue;
    if (next === null) return;
    e.preventDefault();
    onchange(clamp(next), true);
  }
</script>

<!-- Fokussierbarer Trenner (ARIA „separator“ mit Wert ist ein Bedienelement). -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  class="splitter"
  class:dragging
  role="separator"
  aria-orientation="vertical"
  aria-label={label}
  aria-valuenow={value}
  aria-valuemin={min}
  aria-valuemax={max}
  tabindex="0"
  title="Ziehen zum Ändern · Doppelklick: Standardbreite"
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={up}
  ondblclick={() => onchange(defaultValue, true)}
  onkeydown={key}
></div>

<style>
  .splitter {
    position: relative;
    width: var(--splitter-hit);
    margin: 0 calc(var(--splitter-hit) / -2);
    cursor: col-resize;
    z-index: 2;
    touch-action: none;
  }
  /* 1 px Trennlinie in der Mitte */
  .splitter::before {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 50%;
    width: 1px;
    background: var(--line);
  }
  .splitter:hover::after,
  .splitter.dragging::after,
  .splitter:focus-visible::after {
    content: "";
    position: absolute;
    inset: 0 1px;
    border-radius: 2px;
    background: var(--accent-soft);
  }
  .splitter:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: -1px;
  }
</style>
