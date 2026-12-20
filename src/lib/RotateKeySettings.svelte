<script lang="ts">
  // #176: Datenschlüssel erneuern, z. B. bei Verdacht, dass Master-Passwort,
  // Kopfdatei oder eine Token-Antwort in fremde Hände geraten sind.
  import * as api from "./api";

  let { onrotated }: { onrotated?: () => void } = $props();
  let password = $state("");
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  async function rotate(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = "";
    info = "";
    try {
      await api.vaultRotateKey(password);
      info = "Datenschlüssel erneuert. Alte Kopien von Kopfdatei, Passwort und Token-Antworten öffnen den Tresor nicht mehr. Hardware-Token bitte neu einrichten.";
      onrotated?.();
    } catch (err) {
      error = api.errorText(err);
    } finally {
      password = "";
      busy = false;
    }
  }
</script>

<h2 id="erneuern-titel">Datenschlüssel erneuern</h2>
<p class="hint" id="erneuern-hinweis">
  Bei Verdacht, dass Master-Passwort, die Tresor-Kopfdatei oder eine Antwort eines Hardware-Tokens in fremde Hände
  geraten sind: Der Tresor erhält einen neuen Datenschlüssel und wird vollständig neu verschlüsselt. Alle
  Hardware-Token werden entfernt und müssen neu eingerichtet werden. Ältere vollständige Sicherungen des Tresors
  öffnen weiterhin ihren damaligen Stand mit den damaligen Zugangsdaten.
</p>
<form onsubmit={rotate} data-testid="erneuern">
  <label>Master-Passwort
    <input type="password" autocomplete="current-password" bind:value={password} required aria-describedby="erneuern-hinweis" data-testid="erneuern-passwort" />
  </label>
  <button type="submit" class="danger" disabled={busy || !password} data-testid="erneuern-los">
    {busy ? "Wird neu verschlüsselt …" : "Datenschlüssel jetzt erneuern"}
  </button>
</form>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if info}<p class="info" role="status">{info}</p>{/if}

<style>
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-3);
  }
  label {
    display: grid;
    gap: var(--sp-1);
  }
</style>
