<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./lib/api";
  import WipeNotice from "./lib/WipeNotice.svelte";
  import Mailbox from "./lib/Mailbox.svelte";
  import Calendar from "./lib/Calendar.svelte";
  import Contacts from "./lib/Contacts.svelte";
  import type { Mode } from "./lib/ModeSwitch.svelte";
  import Settings from "./lib/Settings.svelte";
  import Icon from "./lib/Icon.svelte";
  import Toasts from "./lib/Toasts.svelte";
  import { showToast } from "./lib/toast.svelte";
  import UpdateNotice from "./lib/UpdateNotice.svelte";
  import { prefs } from "./lib/prefs.svelte";
  import { followTheme } from "./lib/theme";

  type View = "loading" | "setup" | "locked" | "unlocked";

  let view = $state<View>("loading");
  let settingsOpen = $state(false);
  // Bereich: Mail, Kalender oder Kontakte (nur für diese Sitzung).
  let mode = $state<Mode>("mail");
  let composeTo = $state<{ address: string; cc?: string; bcc?: string; subject?: string; body?: string } | null>(null);

  function setMode(m: Mode) {
    composeTo = null;
    mode = m;
  }

  // Strg/⌘ + 1/2/3 wechselt den Bereich.
  function modeKey(e: KeyboardEvent) {
    if (view !== "unlocked" || !(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey) return;
    // Strg/⌘ + Komma: Einstellungen.
    if (e.key === ",") {
      e.preventDefault();
      settingsOpen = true;
      return;
    }
    const m = ({ "1": "mail", "2": "calendar", "3": "contacts" } as const)[e.key as "1" | "2" | "3"];
    if (m) {
      e.preventDefault();
      setMode(m);
    }
  }
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let autoLockMinutes = $state(15);
  // Remote-Wipe „managed“: Hinweis, danach Ansichten neu aufbauen.
  let wipeNotice = $state<api.WipeEvent | null>(null);
  let viewGen = $state(0);

  // Formularfelder; werden nach jedem Vorgang geleert.
  let password = $state("");
  let confirm = $state("");
  // „Master-Passwort vergessen“: Tresor löschen und neu einrichten.
  let forgot = $state(false);
  let resetWord = $state("");

  // Hardware-Token (FIDO2): Entsperren mit PIN und Berührung.
  let tokens = $state<api.HwTokenInfo[]>([]);
  let pin = $state("");
  // Windows: PIN und Berührung im Systemdialog, nicht in der App.
  let systemDialog = $state(false);

  async function refresh() {
    const s = await api.status();
    autoLockMinutes = s.autoLockMinutes;
    view = !s.initialized ? "setup" : s.unlocked ? "unlocked" : "locked";
    if (view === "locked") {
      const t = await api.hwtokenStatus().catch(() => null);
      tokens = t?.factors ?? [];
      systemDialog = t?.systemDialog ?? false;
    }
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
      settingsOpen = true; // als Nächstes ein Konto anlegen
      await refresh();
    });

  const doUnlock = () =>
    run(async () => {
      await api.unlock(password);
      settingsOpen = false;
      await refresh();
    });

  const doUnlockToken = () =>
    run(async () => {
      try {
        await api.unlockHwtoken(pin);
      } finally {
        pin = "";
      }
      settingsOpen = false;
      await refresh();
    });

  const doLock = () => run(api.lock);

  const doReset = () =>
    run(async () => {
      try {
        await api.vaultReset(resetWord);
      } finally {
        resetWord = "";
      }
      forgot = false;
      await refresh();
      info =
        "Der Tresor wurde gelöscht. Lege ein neues Master-Passwort fest. Eine Sicherung kannst du danach unter Einstellungen → Sicherheit wiederherstellen.";
    });

  // Aktivität melden, höchstens alle 20 Sekunden.
  let lastReport = 0;
  function activity() {
    if (view !== "unlocked") return;
    const now = Date.now();
    if (now - lastReport < 20_000) return;
    lastReport = now;
    void api.reportActivity();
  }

  // mailto-Link aus einem anderen Programm: nur entsperrt abholen und als
  // Schreibfenster öffnen; gesperrt wartet er im Kern bis zum Entsperren.
  async function takeMailto() {
    if (view !== "unlocked") return;
    const d = await api.mailtoTake().catch(() => null);
    if (!d) return;
    settingsOpen = false;
    mode = "mail";
    composeTo = { address: d.to, cc: d.cc, bcc: d.bcc, subject: d.subject, body: d.body };
    if (d.ignored.length > 0) showToast(`Aus dem mailto-Link nicht übernommen: ${d.ignored.join(", ")}`, 8000);
  }
  $effect(() => {
    if (view === "unlocked") void takeMailto();
  });

  onMount(() => {
    const stopMailto = api.onMailto(() => void takeMailto()).catch(() => null);
    // Erscheinungsbild: gespeicherte Wahl laden, „System“ folgt live.
    const stopTheme = followTheme(() => prefs.theme);
    void prefs.load();
    const unlisten = api.onLocked((reason) => {
      // Ansichten leeren: Mail- und Einstellungsbereich werden entfernt.
      password = confirm = "";
      view = "locked";
      forgot = false;
      resetWord = "";
      settingsOpen = false;
      mode = "mail";
      composeTo = null;
      error = "";
      info = api.lockReasonText[reason];
    });
    const stopWipe = api
      .onRelayWipe((w) => {
        settingsOpen = false;
        mode = "mail";
        composeTo = null;
        if (w.scope === "all" && w.complete === false) {
          // #184: Nicht alles gelöscht: nie „vollständig gelöscht“ melden.
          wipeNotice = null;
          forgot = false;
          password = confirm = "";
          void refresh().then(() => {
            info = "";
            error = w.vaultDeleted
              ? "Der Betreiber deines Relay hat ein Remote-Wipe angewiesen. Der Tresor wurde gelöscht, aber nicht alles ließ sich entfernen (z. B. Einträge im Schlüsselbund). Bitte prüfe den Schlüsselbund des Systems."
              : "Der Betreiber deines Relay hat ein Remote-Wipe angewiesen, das nicht vollständig ausgeführt werden konnte. Der Tresor wurde NICHT gelöscht. Bitte wende dich an den Betreiber oder setze den Tresor selbst zurück.";
          });
        } else if (w.scope === "all") {
          // Tresor ist gelöscht: zurück zur Einrichtung.
          wipeNotice = null;
          forgot = false;
          password = confirm = "";
          void refresh().then(() => {
            error = "";
            info =
              "Der Betreiber deines Relay hat ein Remote-Wipe angewiesen. Alle Konten, der Tresor und alle lokalen Daten wurden gelöscht. Lege ein neues Master-Passwort fest, um neu zu beginnen.";
          });
        } else {
          viewGen += 1;
          wipeNotice = w;
        }
      })
      .catch(() => null);
    // #152: Ablehnung durch den Server (z. B. Absenderadresse nicht
    // erlaubt, SPF/DKIM) als Meldung; die Nachricht bleibt im Postausgang.
    const stopRejected = api
      .onSendRejected((e) =>
        showToast(
          `Versand über „${e.accountName}“ abgelehnt. Der Server nimmt die Nachricht oder die Absenderadresse nicht an (z. B. SPF/DKIM). Details im Postausgang.`,
          8000,
        ),
      )
      .catch(() => null);
    refresh().catch((e) => (error = api.errorText(e)));
    return () => {
      void stopRejected.then((f) => f?.());
      void stopWipe.then((f) => f?.());
      void stopMailto.then((f) => f?.());
      stopTheme();
      void unlisten.then((f) => f());
    };
  });
</script>

<svelte:window onkeydown={(e) => { activity(); modeKey(e); }} onpointerdown={activity} onpointermove={activity} onwheel={activity} />

{#if view === "unlocked"}
  <div class="app">
    {#key viewGen}
      {#if mode === "mail"}
        <Mailbox onsettings={() => (settingsOpen = true)} onlock={doLock} onmode={setMode} {composeTo} />
      {:else if mode === "calendar"}
        <Calendar onsettings={() => (settingsOpen = true)} onlock={doLock} onmode={setMode} />
      {:else}
        <Contacts
          onsettings={() => (settingsOpen = true)}
          onlock={doLock}
          onmode={setMode}
          oncompose={(address) => {
            mode = "mail";
            composeTo = { address };
          }}
        />
      {/if}
    {/key}
    {#if settingsOpen}
      <Settings {autoLockMinutes} onclose={() => (settingsOpen = false)} />
    {/if}
    {#if wipeNotice}
      <WipeNotice wipe={wipeNotice} onclose={() => (wipeNotice = null)} />
    {/if}
    <Toasts />
    <UpdateNotice />
  </div>
{:else}
  <div class="gate">
    <div class="drag" data-tauri-drag-region></div>
    <main class="card">
      <div class="logo" aria-hidden="true"><Icon name="lock" size="l" /></div>
      <h1>Secure Mailclient</h1>

      {#if view === "loading"}
        <p class="hint">Wird geladen …</p>
      {:else if view === "setup"}
        <h2>Tresor einrichten</h2>
        <p class="hint">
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
      {:else}
        <h2>Gesperrt</h2>
        <form onsubmit={(e) => { e.preventDefault(); doUnlock(); }}>
          <label>Master-Passwort
            <!-- svelte-ignore a11y_autofocus -->
            <input type="password" autocomplete="current-password" bind:value={password} required autofocus />
          </label>
          <button type="submit" disabled={busy}>{busy ? "Wird entsperrt …" : "Entsperren"}</button>
        </form>
        {#if tokens.length > 0}
          <form class="token" onsubmit={(e) => { e.preventDefault(); doUnlockToken(); }} aria-labelledby="token-titel" data-testid="token-entsperren">
            <h3 id="token-titel">Mit Hardware-Token</h3>
            {#if systemDialog}
              <p class="hint" id="token-hinweis">Token anstecken. Windows fragt danach in einem eigenen Fenster nach der PIN und der Berührung, ein zweites Mal für die neue Challenge.</p>
            {:else}
              <p class="hint" id="token-hinweis">Token anstecken, PIN des Tokens eingeben, danach den Token zweimal berühren (Entsperren und neue Challenge).</p>
              <label>PIN des Tokens
                <input type="password" autocomplete="off" bind:value={pin} required minlength="4" maxlength="63" aria-describedby="token-hinweis" data-testid="token-pin" />
              </label>
            {/if}
            <button type="submit" class="secondary" disabled={busy}>{busy ? (systemDialog ? "Bitte im Windows-Fenster bestätigen …" : "Bitte Token berühren …") : "Mit Token entsperren"}</button>
          </form>
        {/if}
        {#if !forgot}
          <button type="button" class="link" onclick={() => { forgot = true; error = ""; info = ""; }} data-testid="passwort-vergessen">
            Master-Passwort vergessen?
          </button>
        {:else}
          <section class="warning forgot" aria-labelledby="vergessen-titel" data-testid="zuruecksetzen">
            <h3 id="vergessen-titel">Tresor zurücksetzen</h3>
            <p>
              Das Master-Passwort lässt sich nicht wiederherstellen. Zurücksetzen löscht alle Daten dieses Programms
              auf diesem Gerät endgültig: Nachrichten-Kopien, Entwürfe, Postausgang, private Schlüssel, Kalender und
              Kontakte. Nachrichten auf dem Server bleiben erhalten. Mit einer Sicherung und ihrem
              Wiederherstellungsgeheimnis lassen sich Schlüssel, Entwürfe und Postausgang danach zurückholen.
            </p>
            <p class="hint" data-testid="zuruecksetzen-restdaten">
              Gelöscht werden die Dateien des Tresors; sicheres Überschreiben ist nicht garantiert. Auf SSDs und
              Dateisystemen, die beim Schreiben kopieren (z. B. APFS, Btrfs), können verschlüsselte Reste auf dem
              Datenträger bleiben, die sich mit dem bisherigen Master-Passwort unter Umständen noch öffnen lassen.
              Ältere Sicherungen bleiben mit ihrem Wiederherstellungsgeheimnis lesbar. Schalte deshalb die
              Festplattenverschlüsselung des Systems ein (FileVault, BitLocker, LUKS).
            </p>
            <form onsubmit={(e) => { e.preventDefault(); doReset(); }}>
              <label>Zum Bestätigen „{api.RESET_WORD}“ eingeben
                <input type="text" autocomplete="off" spellcheck="false" bind:value={resetWord} required data-testid="zuruecksetzen-wort" />
              </label>
              <div class="actions">
                <button type="submit" class="danger" disabled={busy || resetWord.trim() !== api.RESET_WORD} data-testid="zuruecksetzen-los">
                  Alles löschen und neu einrichten
                </button>
                <button type="button" class="secondary" onclick={() => { forgot = false; resetWord = ""; }}>Abbrechen</button>
              </div>
            </form>
          </section>
        {/if}
      {/if}

      {#if error}<p class="error" role="alert">{error}</p>{/if}
      {#if info}<p class="info" role="status">{info}</p>{/if}
    </main>
  </div>
{/if}

<style>
  .app {
    height: 100%;
    position: relative;
  }
  .gate {
    height: 100%;
    display: grid;
    place-items: center;
    background: var(--bg-sidebar);
    position: relative;
  }
  .drag {
    position: absolute;
    inset: 0 0 auto 0;
    height: var(--titlebar-h);
  }
  .card {
    width: min(420px, calc(100% - 2 * var(--sp-5)));
    background: var(--bg-content);
    border-radius: var(--radius-l);
    box-shadow: var(--shadow-dialog);
    padding: var(--sp-6) var(--sp-6) var(--sp-5);
    display: grid;
    gap: var(--sp-2);
  }
  .card h1 {
    margin: 0;
  }
  .card h2 {
    margin: var(--sp-2) 0 0;
  }
  .card form {
    margin-top: var(--sp-2);
  }
  .card form button {
    justify-self: stretch;
  }
  .link {
    justify-self: center;
    background: none;
    border: none;
    padding: var(--sp-1);
    color: var(--link);
    font-size: var(--fs-s);
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .token {
    margin-top: var(--sp-3);
    padding-top: var(--sp-3);
    border-top: 1px solid var(--line);
  }
  .token h3 {
    margin: 0;
    font-size: var(--fs-m);
  }
  .token p {
    margin: 0;
  }
  .forgot {
    display: grid;
    gap: var(--sp-2);
    margin-top: var(--sp-2);
  }
  .forgot h3 {
    margin: 0;
    font-size: var(--fs-m);
  }
  .forgot p {
    margin: 0;
  }
  .forgot .actions {
    display: flex;
    gap: var(--sp-2);
  }
  .logo {
    width: 44px;
    height: 44px;
    border-radius: var(--radius-l);
    background: var(--accent-soft);
    color: var(--accent);
    display: flex;
    align-items: center;
    justify-content: center;
  }
</style>
