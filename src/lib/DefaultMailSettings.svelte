<script lang="ts">
  // Einstellungen → Sicherheit → Standard-Mailprogramm: mailto-Links in
  // dieser App öffnen. macOS: Auswahl in Apple Mail; Windows/Linux: Knopf.
  import { onMount } from "svelte";
  import * as api from "./api";

  let info = $state<api.DefaultMailInfo | null>(null);
  let busy = $state(false);
  let error = $state("");
  let done = $state("");

  onMount(() => {
    api.mailtoStatus().then(
      (i) => (info = i),
      () => (info = null),
    );
  });

  async function register() {
    busy = true;
    error = done = "";
    try {
      await api.mailtoRegisterDefault();
      done =
        info?.platform === "windows"
          ? "Angemeldet. Wähle in den geöffneten Standard-Apps unter „E-Mail“ den Secure Mailclient."
          : "Der Secure Mailclient öffnet jetzt mailto-Links.";
      info = await api.mailtoStatus().catch(() => info);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<h2 id="standard-titel">Standard-Mailprogramm</h2>
<p class="hint">
  Klicks auf E-Mail-Adressen (mailto-Links) in anderen Programmen öffnen hier ein neues Schreibfenster mit Empfänger,
  Betreff und Text aus dem Link. Anhänge aus Links werden nie übernommen, gesendet wird nur auf deinen Klick.
</p>
{#if info?.platform === "macos"}
  <ol class="steps" data-testid="standard-macos">
    <li>Apple Mail öffnen (dort muss ein Konto eingerichtet sein).</li>
    <li>Mail → Einstellungen → Allgemein.</li>
    <li>Unter „Standard-E-Mail-Programm“ den Secure Mailclient wählen.</li>
  </ol>
{:else if info}
  {#if info.registered}<p class="status" data-testid="standard-status">Als Programm für mailto-Links angemeldet.</p>{/if}
  <button type="button" disabled={busy} onclick={register} data-testid="standard-festlegen">
    Als Standard-Mailprogramm festlegen
  </button>
{/if}
{#if done}<p class="info" role="status">{done}</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .steps {
    margin: 0;
    padding-left: var(--sp-5);
    color: var(--text);
    font-size: var(--fs-base);
  }
  .status {
    margin: 0 0 var(--sp-2);
    color: var(--text);
  }
</style>
