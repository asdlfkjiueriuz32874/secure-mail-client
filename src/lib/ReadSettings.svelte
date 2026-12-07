<script lang="ts">
  // Einstellungen → Darstellung → Lesen: Verweildauer, nach der eine
  // angezeigte ungelesene Nachricht als gelesen gilt.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { loadReadAfter, readAfter, setReadAfter } from "./readAfter.svelte";

  let error = $state("");
  onMount(() => void loadReadAfter());

  async function change(v: string) {
    error = "";
    try {
      await setReadAfter(Number(v));
    } catch (e) {
      error = api.errorText(e);
    }
  }
</script>

<h2 id="lesen-titel">Lesen</h2>
<label class="row" for="lesen-nach">
  Als gelesen markieren nach
  <select id="lesen-nach" value={readAfter.seconds} onchange={(e) => change(e.currentTarget.value)} data-testid="lesen-nach">
    {#each api.READ_AFTER_CHOICES as s (s)}
      <option value={s}>{s === 1 ? "1 Sekunde" : `${s} Sekunden`}{s === 3 ? " (Standard)" : ""}</option>
    {/each}
  </select>
</label>
<p class="hint">
  So lange muss eine ungelesene Nachricht im Lesebereich angezeigt werden. Ohne Fensterfokus pausiert die Zeit;
  ein Wechsel zu einer anderen Nachricht bricht ab.
</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    color: var(--text);
    font-size: var(--fs-base);
  }
</style>
