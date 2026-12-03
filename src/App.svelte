<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./lib/api";
  import Mailbox from "./lib/Mailbox.svelte";
  import Settings from "./lib/Settings.svelte";

  type View = "loading" | "setup" | "locked" | "unlocked";
  type Page = "mail" | "settings";

  let view = $state<View>("loading");
  let page = $state<Page>("mail");
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let autoLockMinutes = $state(15);

  // Formularfelder; werden nach jedem Vorgang geleert.
  let password = $state("");
  let confirm = $state("");

  async function refresh() {
    const s = await api.status();
    autoLockMinutes = s.autoLockMinutes;
    view = !s.initialized ? "setup" : s.unlocked ? "unlocked" : "locked";
  }

  async function run(action: () => Promise<void>) {
    busy = true;
    error = "";
    info = "";
    try {
      await action();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
      password = confirm = "";
    }
  }

  const doSetup = () =>
    run(async () => {
      await api.setup(password, confirm);
      page = "settings"; // als Nächstes ein Konto anlegen
      await refresh();
    });

  const doUnlock = () =>
    run(async () => {
      await api.unlock(password);
      page = "mail";
      await refresh();
    });

  const doLock = () => run(api.lock);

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
      // Ansichten leeren: Mail- und Einstellungsbereich werden entfernt.
      password = confirm = "";
      view = "locked";
      error = "";
      info = api.lockReasonText[reason];
    });
    refresh().catch((e) => (error = api.errorText(e)));
    return () => void unlisten.then((f) => f());
  });
</script>

<svelte:window onkeydown={activity} onpointerdown={activity} onpointermove={activity} onwheel={activity} />

{#if view === "unlocked"}
  <div class="app">
    <header class="topbar">
      <strong>Secure Mailclient</strong>
      <nav>
        <button type="button" class="tab" class:active={page === "mail"} onclick={() => (page = "mail")}>Post</button>
        <button type="button" class="tab" class:active={page === "settings"} onclick={() => (page = "settings")}>
          Einstellungen
        </button>
      </nav>
      <button type="button" onclick={doLock} disabled={busy}>Sperren</button>
    </header>
    <main class="content">
      {#if page === "mail"}
        <Mailbox />
      {:else}
        <Settings {autoLockMinutes} />
      {/if}
    </main>
  </div>
{:else}
  <main class="center">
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
    {:else}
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
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if info}<p class="info" role="status">{info}</p>{/if}
  </main>
{/if}
