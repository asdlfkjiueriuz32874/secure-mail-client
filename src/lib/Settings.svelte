<script lang="ts">
  import * as api from "./api";
  import Accounts from "./Accounts.svelte";
  import Keys from "./Keys.svelte";

  let props: { autoLockMinutes: number } = $props();

  // Startwert aus dem Status; danach bearbeitet das Formular eine eigene Kopie.
  let autoLockMinutes = $state(0);
  $effect.pre(() => {
    autoLockMinutes = props.autoLockMinutes;
  });
  let oldPassword = $state("");
  let newPassword = $state("");
  let newConfirm = $state("");
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  async function run(action: () => Promise<void>, success: string) {
    busy = true;
    error = "";
    info = "";
    try {
      await action();
      info = success;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
      oldPassword = newPassword = newConfirm = "";
    }
  }
</script>

<div class="settings">
  <Accounts />

  <Keys />

  <section>
    <h2>Automatische Sperre</h2>
    <form onsubmit={(e) => { e.preventDefault(); run(() => api.setAutoLockMinutes(autoLockMinutes), "Sperrzeit gespeichert."); }}>
      <label>Sperren nach Inaktivität (Minuten)
        <input type="number" min="1" max="1440" step="1" bind:value={autoLockMinutes} required />
      </label>
      <p class="hint">Der Tresor wird außerdem gesperrt, sobald das System gesperrt wird oder in den Ruhezustand geht.</p>
      <button type="submit" disabled={busy}>Speichern</button>
    </form>
  </section>

  <section>
    <h2>Master-Passwort ändern</h2>
    <form onsubmit={(e) => { e.preventDefault(); run(() => api.changePassword(oldPassword, newPassword, newConfirm), "Passwort geändert."); }}>
      <label>Aktuelles Passwort
        <input type="password" autocomplete="current-password" bind:value={oldPassword} required />
      </label>
      <label>Neues Passwort
        <input type="password" autocomplete="new-password" bind:value={newPassword} required minlength={api.MIN_PASSWORD_CHARS} />
      </label>
      <label>Neues Passwort wiederholen
        <input type="password" autocomplete="new-password" bind:value={newConfirm} required />
      </label>
      <button type="submit" disabled={busy}>Passwort ändern</button>
    </form>
  </section>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
</div>

<style>
  .settings {
    max-width: 620px;
    margin: 0 auto;
    padding: 1.25rem;
  }
</style>
