<script lang="ts">
  // Einstellungen → Darstellung → Markierte Nachrichten (#169): Schriftfarbe
  // markierter Nachrichten in der Nachrichtenliste.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { FLAG_COLORS, flagColor, loadFlagColor, setFlagColor } from "./flagColor.svelte";

  let error = $state("");
  onMount(() => void loadFlagColor());

  async function choose(sel: HTMLSelectElement) {
    const v = sel.value as api.FlagColor;
    if (v === flagColor.value) return;
    const before = flagColor.value;
    error = "";
    try {
      await setFlagColor(v);
    } catch (e) {
      flagColor.value = before;
      sel.value = before;
      error = api.errorText(e);
    }
  }
</script>

<h2 id="markiert-titel">Markierte Nachrichten</h2>
<div class="row">
  <label for="markiert-farbe">Schriftfarbe in der Nachrichtenliste</label>
  <select id="markiert-farbe" value={flagColor.value} onchange={(e) => void choose(e.currentTarget)} aria-describedby="markiert-hinweis" data-testid="markiert-farbe">
    {#each FLAG_COLORS as c (c.value)}
      <option value={c.value}>{c.label}</option>
    {/each}
  </select>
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
