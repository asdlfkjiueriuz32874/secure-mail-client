<script lang="ts">
  // Einstellungen → Darstellung → Nachrichten: HTML-Fassung standardmäßig
  // anzeigen (Standard aus). Fremde Bilder bleiben auf Wunsch je Nachricht.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { htmlDefault, loadHtmlDefault, setHtmlDefault } from "./htmlDefault.svelte";

  let error = $state("");
  onMount(() => void loadHtmlDefault());

  async function change(box: HTMLInputElement) {
    error = "";
    try {
      await setHtmlDefault(box.checked);
    } catch (e) {
      box.checked = htmlDefault.on;
      error = api.errorText(e);
    }
  }
</script>

<h2 id="nachrichten-titel">Nachrichten</h2>
<label class="check">
  <input type="checkbox" checked={htmlDefault.on} onchange={(e) => change(e.currentTarget)} aria-describedby="html-standard-hinweis" data-testid="html-standard" />
  HTML-Fassung standardmäßig anzeigen
</label>
<p class="hint" id="html-standard-hinweis">
  Nachrichten mit HTML-Teil öffnen dann direkt in der abgeschotteten HTML-Ansicht (bereinigt, ohne Skripte). Fremde
  Bilder lädt die App weiterhin nur auf deinen Klick; „Text“ bleibt je Nachricht wählbar. Aus: Standard reiner Text.
</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
</style>
