<script lang="ts">
  // Einstellungen → Kalender & Kontakte → Serientermine (Feature 36).
  import { onMount } from "svelte";
  import * as api from "./api";
  import { loadSeriesEdit, seriesEdit, setSeriesEdit } from "./seriesEdit.svelte";

  let error = $state("");
  onMount(() => void loadSeriesEdit());

  async function change(on: boolean) {
    error = "";
    try {
      await setSeriesEdit(on);
    } catch (e) {
      error = api.errorText(e);
    }
  }
</script>

<h2 id="serien-titel">Serientermine</h2>
<label class="row">
  <input
    type="checkbox"
    checked={seriesEdit.on}
    onchange={(e) => change(e.currentTarget.checked)}
    aria-describedby="serien-hinweis"
    data-testid="serien-bearbeiten"
  />
  Serientermine bearbeiten und anlegen
</label>
<p class="hint" id="serien-hinweis">
  Standard aus: Wiederkehrende Termine sind dann nur lesbar. Eingeschaltet lässt sich ein einzelner Termin oder die
  ganze Serie ändern und ein einmaliger Termin in eine Serie umwandeln. Änderungen gehen wie alle anderen an den Server;
  bei einem Konflikt bleiben beide Fassungen sichtbar.
</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
</style>
