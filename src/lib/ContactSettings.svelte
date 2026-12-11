<script lang="ts">
  // Einstellungen → Kontakte (#157): Platz für künftige Einstellungen.
  // Noch nicht verfügbare Funktionen erscheinen ausgegraut mit „folgt“
  // (AGENTS.md Abschnitt 12.13).
  let { ongoto }: { ongoto?: () => void } = $props();
</script>

<h2 id="kontakte-titel">Kontakte</h2>
<p class="hint">
  Für Kontakte gibt es noch keine eigenen Einstellungen. Adressbücher, ihre Farben und die zugehörigen Konten
  (CardDAV) verwaltest du im Reiter „Kalender“ unter den Kalender- und Kontaktkonten.
</p>
<p class="soon" aria-disabled="true" data-testid="kontakte-folgt">Weitere Einstellungen für Kontakte <small>folgt</small></p>
{#if ongoto}
  <button type="button" class="small secondary" onclick={ongoto} data-testid="zu-kontaktkonten">Zu den Kontaktkonten</button>
{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-1);
  }
  .hint {
    margin: 0 0 var(--sp-3);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .soon {
    margin: 0 0 var(--sp-3);
    color: var(--text-2);
  }
  .soon small {
    margin-left: var(--sp-1);
    padding: 0 var(--sp-1);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }
</style>
