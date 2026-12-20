<script lang="ts">
  // Einstellungen → Darstellung → Markierte Nachrichten (#169): Schriftfarbe
  // markierter Nachrichten in der Nachrichtenliste.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { FLAG_COLORS, flagColor, loadFlagColor, setFlagColor } from "./flagColor.svelte";

  let error = $state("");
  onMount(() => void loadFlagColor());

  // #173: Farbpunkte im Mac-Stil statt Auswahlliste. Umschaltknöpfe mit
  // aria-pressed in einer Gruppe (Name je Punkt per aria-label/Tooltip);
  // Pfeiltasten wandern zwischen den Punkten.
  let group = $state<HTMLDivElement | null>(null);

  async function choose(v: api.FlagColor) {
    if (v === flagColor.value) return;
    const before = flagColor.value;
    error = "";
    try {
      await setFlagColor(v);
    } catch (e) {
      flagColor.value = before;
      error = api.errorText(e);
    }
  }

  function arrows(e: KeyboardEvent) {
    const keys = ["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp", "Home", "End"];
    if (!keys.includes(e.key)) return;
    const btns = [...(group?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const i = btns.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    e.preventDefault();
    const n = btns.length;
    const next =
      e.key === "Home" ? 0 : e.key === "End" ? n - 1 : e.key === "ArrowRight" || e.key === "ArrowDown" ? (i + 1) % n : (i + n - 1) % n;
    btns[next]?.focus();
  }
</script>

<h2 id="markiert-titel">Markierte Nachrichten</h2>
<div class="row">
  <span id="markiert-farbe-titel">Schriftfarbe in der Nachrichtenliste</span>
  <div
    class="picker"
    role="group"
    aria-labelledby="markiert-farbe-titel"
    aria-describedby="markiert-hinweis"
    bind:this={group}
    data-testid="markiert-farbe"
  >
    {#each FLAG_COLORS as c (c.value)}
      <button
        type="button"
        class="opt"
        aria-label={c.label}
        title={c.label}
        aria-pressed={flagColor.value === c.value}
        data-value={c.value}
        onclick={() => void choose(c.value)}
        onkeydown={arrows}
        data-testid="markiert-farbe-{c.value}"
      >
        <span class="dot" class:none={c.value === "none"} data-flag-dot={c.value} aria-hidden="true"></span>
      </button>
    {/each}
  </div>
  <span class="sample" data-flag-sample={flagColor.value} aria-hidden="true" data-testid="markiert-beispiel">Beispiel: Markierte Nachricht</span>
</div>
<p class="hint" id="markiert-hinweis">Absender und Betreff markierter Nachrichten erscheinen in dieser Farbe. Ausgewählte Nachrichten bleiben in der Auswahlfarbe.</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-3);
    font-size: var(--fs-base);
  }
  .sample {
    font-weight: 500;
  }
  /* Wie PalettePicker: runde Punkte, gewählter mit Ring. */
  .picker {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    flex-wrap: wrap;
  }
  .opt {
    all: unset;
    display: inline-flex;
    padding: 2px;
    border-radius: 50%;
    cursor: pointer;
  }
  .opt:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .dot {
    width: 14px;
    height: 14px;
    border-radius: 50%;
    box-shadow: 0 0 0 1px var(--line-strong);
  }
  .opt[aria-pressed="true"] .dot {
    box-shadow:
      0 0 0 2px var(--bg-content),
      0 0 0 4px var(--text);
  }
  /* „Keine“: leerer Kreis mit Schrägstrich. */
  .dot.none {
    background: linear-gradient(135deg, transparent 45%, var(--text-2) 45% 55%, transparent 55%), var(--bg-content);
  }
  [data-flag-dot="red"] {
    background: var(--flag-text-red);
  }
  [data-flag-dot="orange"] {
    background: var(--flag-text-orange);
  }
  [data-flag-dot="green"] {
    background: var(--flag-text-green);
  }
  [data-flag-dot="blue"] {
    background: var(--flag-text-blue);
  }
  [data-flag-dot="purple"] {
    background: var(--flag-text-purple);
  }
  [data-flag-sample="red"] {
    color: var(--flag-text-red);
  }
  [data-flag-sample="orange"] {
    color: var(--flag-text-orange);
  }
  [data-flag-sample="green"] {
    color: var(--flag-text-green);
  }
  [data-flag-sample="blue"] {
    color: var(--flag-text-blue);
  }
  [data-flag-sample="purple"] {
    color: var(--flag-text-purple);
  }
  [data-flag-sample="none"] {
    color: var(--text);
  }
</style>
