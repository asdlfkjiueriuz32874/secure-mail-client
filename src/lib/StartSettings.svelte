<script lang="ts">
  // Einstellungen → Sicherheit: mit dem System starten. Die App startet dann
  // ausgeblendet im Tray bzw. in der Menüleiste und – wie jeder Start –
  // gesperrt (AGENTS.md Abschn. 7).
  import { onMount } from "svelte";
  import * as api from "./api";

  let on = $state<boolean | null>(null);
  let tray = $state(true);
  let error = $state("");

  onMount(async () => {
    try {
      tray = await api.trayAvailable();
      on = await api.autostartGet();
    } catch (e) {
      error = api.errorText(e);
    }
  });

  async function set(v: boolean) {
    error = "";
    try {
      on = await api.autostartSet(v);
    } catch (e) {
      error = api.errorText(e);
    }
  }
</script>

<h2 id="start-titel">Start</h2>
{#if on !== null}
  <label class="check">
    <input type="checkbox" checked={on} onchange={(e) => set(e.currentTarget.checked)} data-testid="autostart" />
    Mit dem System starten
  </label>
{/if}
<p class="hint">
  Die App startet dann gesperrt{tray ? " und ausgeblendet im Tray bzw. in der Menüleiste" : ""}. Neue Mails und
  Erinnerungen meldet sie wie in „Mitteilungen“ eingestellt.
  {#if tray}Das Fenster zu schließen blendet es nur aus; „Beenden“ im Tray-Menü beendet die App.{/if}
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
