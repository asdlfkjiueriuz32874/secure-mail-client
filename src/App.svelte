<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./lib/api";
  import Accounts from "./lib/Accounts.svelte";

  type View = "loading" | "setup" | "locked" | "unlocked";

  let view = $state<View>("loading");
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  // Formularfelder; werden nach jedem Vorgang geleert.
  let password = $state("");
  let confirm = $state("");
  let oldPassword = $state("");
  let newPassword = $state("");
  let newConfirm = $state("");
  let autoLockMinutes = $state(15);

  function clearFields() {
    password = confirm = oldPassword = newPassword = newConfirm = "";
  }

  async function refresh() {
    const s = await api.status();
    autoLockMinutes = s.autoLockMinutes;
    view = !s.initialized ? "setup" : s.unlocked ? "unlocked" : "locked";
  }

  async function run(action: () => Promise<void>, success = "") {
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
      clearFields();
    }
  }

  const doSetup = () =>
    run(async () => {
      await api.setup(password, confirm);
      await refresh();
    });

  const doUnlock = () =>
    run(async () => {
      await api.unlock(password);
      await refresh();
    });

  const doLock = () => run(api.lock);

  const doSaveAutoLock = () =>
    run(() => api.setAutoLockMinutes(autoLockMinutes), "Sperrzeit gespeichert.");

  const doChangePassword = () =>
    run(() => api.changePassword(oldPassword, newPassword, newConfirm), "Passwort geändert.");

  // Aktivität melden, höchstens alle 20 Sekunden.
  let lastReport = 0;
  function activity() {
    if (view !== "unlocked") return;
    const now = Date.now();
    if (now - lastReport < 20_000) return;
    lastReport = now;
    void api.reportActivity();
  }

  onMount(() => {
    const unlisten = api.onLocked((reason) => {
      clearFields();
      view = "locked";
      error = "";
      info = api.lockReasonText[reason];
    });
    refresh().catch((e) => (error = api.errorText(e)));
    return () => void unlisten.then((f) => f());
  });
</script>

<svelte:window onkeydown={activity} onpointerdown={activity} onpointermove={activity} onwheel={activity} />

<main>
  <h1>Secure Mailclient</h1>

  {#if view === "loading"}
    <p>Wird geladen …</p>
  {:else if view === "setup"}
    <section>
      <h2>Tresor einrichten</h2>
      <p>
        Lege ein Master-Passwort fest. Es schützt alle lokalen Daten und lässt sich nicht
        wiederherstellen. Mindestens {api.MIN_PASSWORD_CHARS} Zeichen.
      </p>
      <form onsubmit={(e) => { e.preventDefault(); doSetup(); }}>
        <label>Master-Passwort
          <input type="password" autocomplete="new-password" bind:value={password} required minlength={api.MIN_PASSWORD_CHARS} />
        </label>
        <label>Passwort wiederholen
          <input type="password" autocomplete="new-password" bind:value={confirm} required />
        </label>
        <button type="submit" disabled={busy}>{busy ? "Wird eingerichtet …" : "Tresor anlegen"}</button>
      </form>
    </section>
  {:else if view === "locked"}
    <section>
      <h2>Gesperrt</h2>
      <form onsubmit={(e) => { e.preventDefault(); doUnlock(); }}>
        <label>Master-Passwort
          <!-- svelte-ignore a11y_autofocus -->
          <input type="password" autocomplete="current-password" bind:value={password} required autofocus />
        </label>
        <button type="submit" disabled={busy}>{busy ? "Wird entsperrt …" : "Entsperren"}</button>
      </form>
    </section>
  {:else}
    <section>
      <div class="row">
        <h2>Entsperrt</h2>
        <button type="button" onclick={doLock} disabled={busy}>Jetzt sperren</button>
      </div>
      <p class="hint">Postfach, Kalender und Kontakte folgen in den nächsten Schritten.</p>
    </section>

    <Accounts />

    <section>
      <h2>Automatische Sperre</h2>
      <form onsubmit={(e) => { e.preventDefault(); doSaveAutoLock(); }}>
        <label>Sperren nach Inaktivität (Minuten)
          <input type="number" min="1" max="1440" step="1" bind:value={autoLockMinutes} required />
        </label>
        <p class="hint">Der Tresor wird außerdem gesperrt, sobald das System gesperrt wird oder in den Ruhezustand geht.</p>
        <button type="submit" disabled={busy}>Speichern</button>
      </form>
    </section>

    <section>
      <h2>Master-Passwort ändern</h2>
      <form onsubmit={(e) => { e.preventDefault(); doChangePassword(); }}>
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
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
</main>
