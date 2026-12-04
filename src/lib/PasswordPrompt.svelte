<script lang="ts">
  // Passwort von Hand, wenn der Schlüsselbund den Zugriff verweigert oder
  // keines hat. Standard: wieder im Schlüsselbund speichern; sonst gilt es
  // nur bis zur nächsten Sperre.
  import * as api from "./api";

  let {
    account,
    onclose,
  }: {
    account: { id: string; name: string; email: string };
    /** `true`: gespeichert, Vorgang erneut versuchen. */
    onclose: (saved: boolean) => void;
  } = $props();

  let password = $state("");
  let remember = $state(true);
  let busy = $state(false);
  let error = $state("");

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!password) return;
    busy = true;
    error = "";
    try {
      await api.accountPassword(account.id, password, remember);
      password = "";
      onclose(true);
    } catch (err) {
      error = api.errorText(err);
    } finally {
      busy = false;
      password = "";
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      password = "";
      onclose(false);
    }
  }
</script>

<div class="backdrop" role="presentation">
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="pw-title" tabindex="-1" onkeydown={key}>
    <form onsubmit={save}>
      <h2 id="pw-title">Passwort für {account.name}</h2>
      <p class="hint">
        Der Schlüsselbund des Systems hat den Zugriff verweigert oder kein Passwort für {account.email}
        geliefert. Gib das Passwort hier ein.
      </p>
      <!-- svelte-ignore a11y_autofocus -->
      <label>Passwort <input type="password" bind:value={password} autocomplete="current-password" required autofocus data-testid="pw-eingabe" /></label>
      <label class="check">
        <input type="checkbox" bind:checked={remember} data-testid="pw-merken" />
        Im Schlüsselbund speichern (sonst nur bis zur nächsten Sperre)
      </label>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button type="submit" disabled={busy || !password}>Übernehmen</button>
        <button type="button" class="secondary" onclick={() => onclose(false)}>Abbrechen</button>
      </div>
    </form>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-overlay);
    z-index: 30;
  }
  .dialog {
    width: min(420px, 92vw);
    padding: var(--sp-5);
    border-radius: var(--radius-l);
    background: var(--bg-content);
    box-shadow: var(--shadow-dialog);
  }
  form {
    display: grid;
    gap: var(--sp-3);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }
  .hint {
    margin: 0;
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-weight: 400;
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
  }
</style>
