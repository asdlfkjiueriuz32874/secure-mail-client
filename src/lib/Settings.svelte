<script lang="ts">
  import CryptoSettings from "./CryptoSettings.svelte";
  import BackupSettings from "./BackupSettings.svelte";
  import HwTokenSettings from "./HwTokenSettings.svelte";
  import RotateKeySettings from "./RotateKeySettings.svelte";
  import RelaySettings from "./RelaySettings.svelte";
  import LabelSettings from "./LabelSettings.svelte";
  import RulesSettings from "./RulesSettings.svelte";
  import StartSettings from "./StartSettings.svelte";
  import HtmlDefaultSettings from "./HtmlDefaultSettings.svelte";
  import FlagColorSettings from "./FlagColorSettings.svelte";
  import DefaultMailSettings from "./DefaultMailSettings.svelte";
  import ReadSettings from "./ReadSettings.svelte";
  import ConversationSettings from "./ConversationSettings.svelte";
  import UpdateSettings from "./UpdateSettings.svelte";
  import CalendarSettings from "./CalendarSettings.svelte";
  import WorkHoursSettings from "./WorkHoursSettings.svelte";
  import ContactSettings from "./ContactSettings.svelte";
  // Einstellungen als Dialog mit Reitern: Konten, Kalender, Kontakte,
  // Schlüssel, Mitteilungen, Sicherheit, Relay, Regeln, Darstellung.
  import { onMount } from "svelte";
  import * as api from "./api";
  import Accounts from "./Accounts.svelte";
  import Keys from "./Keys.svelte";
  import DavAccounts from "./DavAccounts.svelte";
  import Notifications from "./Notifications.svelte";
  import Icon from "./Icon.svelte";
  import { prefs } from "./prefs.svelte";
  import { THEME_PREFS, type ThemePref } from "./theme";

  let props: { autoLockMinutes: number; onclose?: () => void; initialTab?: Tab } = $props();

  type Tab = "konten" | "kalender" | "kontakte" | "schluessel" | "mitteilungen" | "sicherheit" | "relay" | "regeln" | "darstellung";
  const TABS: { id: Tab; label: string; icon: string }[] = [
    { id: "konten", label: "Konten", icon: "user" },
    // #157: eigene Reiter für Kalender und Kontakte. Die Kalender- und
    // Kontaktkonten (CalDAV/CardDAV) stehen im Reiter Kalender.
    { id: "kalender", label: "Kalender", icon: "calendar" },
    { id: "kontakte", label: "Kontakte", icon: "contacts" },
    { id: "schluessel", label: "Schlüssel", icon: "key" },
    { id: "mitteilungen", label: "Mitteilungen", icon: "bell" },
    { id: "sicherheit", label: "Sicherheit", icon: "lock" },
    { id: "relay", label: "Relay", icon: "relay" },
    { id: "regeln", label: "Regeln", icon: "rules" },
    { id: "darstellung", label: "Darstellung", icon: "eye" },
  ];
  let tab = $state<Tab>("konten");

  // Fuß: Version und Build-Kennung des Releases.
  let about = $state<api.AppInfo | null>(null);
  const versionText = $derived.by(() => {
    if (!about) return "";
    if (about.version === "0.0.0" && !about.runId) return "Entwicklungsversion";
    let t = `Version ${about.version}`;
    if (about.runId) t += ` · Build ${about.runId}`;
    if (about.commit) t += ` · ${about.commit}`;
    return t;
  });

  // Startwert aus dem Status; danach bearbeitet das Formular eine eigene Kopie.
  let autoLockMinutes = $state(0);
  $effect.pre(() => {
    autoLockMinutes = props.autoLockMinutes;
    if (props.initialTab) tab = props.initialTab;
  });
  let oldPassword = $state("");
  let newPassword = $state("");
  let newConfirm = $state("");
  // #176: Beim Passwortwechsel den Datenschlüssel erneuern (Standard an).
  let rotateOnChange = $state(true);
  let tokenGen = $state(0);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  function changePassword() {
    const [o, n, c, rotate] = [oldPassword, newPassword, newConfirm, rotateOnChange];
    void run(async () => {
      await api.changePassword(o, n, c);
      if (rotate) {
        await api.vaultRotateKey(n).catch((e) => {
          throw `Passwort geändert, Datenschlüssel aber nicht erneuert: ${api.errorText(e)}`;
        });
        tokenGen += 1;
      }
    }, rotate ? "Passwort geändert und Datenschlüssel erneuert. Hardware-Token bitte neu einrichten." : "Passwort geändert.");
  }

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

  const themeLabel: Record<ThemePref, string> = { system: "System", light: "Hell", dark: "Dunkel" };

  let dialog = $state<HTMLDivElement | null>(null);
  function keydown(e: KeyboardEvent) {
    if (e.key === "Escape" && props.onclose) {
      e.preventDefault();
      props.onclose();
    }
  }
  onMount(() => {
    dialog?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
    api.appInfo().then(
      (i) => (about = i),
      () => (about = null),
    );
  });

  function tabKey(e: KeyboardEvent) {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const i = TABS.findIndex((t) => t.id === tab);
    const next = TABS[(i + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length]!;
    tab = next.id;
    dialog?.querySelector<HTMLElement>(`#tab-${next.id}`)?.focus();
  }
</script>

<div class="overlay" role="presentation" onkeydown={keydown}>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="settings-title" bind:this={dialog}>
    <h1 id="settings-title" class="sr-only">Einstellungen</h1>
    <div class="tabs" role="tablist" aria-label="Einstellungen" tabindex="-1" onkeydown={tabKey}>
      {#each TABS as t (t.id)}
        <button
          type="button"
          role="tab"
          id={`tab-${t.id}`}
          aria-selected={tab === t.id}
          aria-controls={`panel-${t.id}`}
          tabindex={tab === t.id ? 0 : -1}
          class="tab"
          onclick={() => (tab = t.id)}
        >
          <Icon name={t.icon} size="l" />
          <span>{t.label}</span>
        </button>
      {/each}
      {#if props.onclose}
        <button type="button" class="iconbtn close" aria-label="Einstellungen schließen" title="Schließen (Esc)" onclick={props.onclose}>
          <Icon name="close" />
        </button>
      {/if}
    </div>

    <div class="panel" role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
      {#if tab === "konten"}
        <Accounts />
      {:else if tab === "kalender"}
        <section class="calview" aria-labelledby="kalender-ansicht-titel"><CalendarSettings /></section>
        <section class="calview" aria-labelledby="arbeitszeit-titel"><WorkHoursSettings /></section>
        <DavAccounts />
      {:else if tab === "kontakte"}
        <div class="cards">
          <section class="card" aria-labelledby="kontakte-titel">
            <ContactSettings
              ongoto={() => {
                tab = "kalender";
                dialog?.querySelector<HTMLElement>("#tab-kalender")?.focus();
              }}
            />
          </section>
        </div>
      {:else if tab === "mitteilungen"}
        <Notifications />
      {:else if tab === "schluessel"}
        <Keys />
      {:else if tab === "regeln"}
        <RulesSettings />
      {:else if tab === "relay"}
        <div class="cards">
          <section class="card" aria-labelledby="relay-titel"><RelaySettings /></section>
        </div>
      {:else if tab === "sicherheit"}
        <div class="cards">
          <section class="card" aria-labelledby="krypto-titel"><CryptoSettings /></section>
          <section class="card" aria-labelledby="start-titel"><StartSettings /></section>
          <section class="card" aria-labelledby="standard-titel"><DefaultMailSettings /></section>
          <section class="card" aria-labelledby="update-titel"><UpdateSettings /></section>
          <section class="card" aria-labelledby="sicherung-titel"><BackupSettings /></section>
          {#key tokenGen}<section class="card" aria-labelledby="hwtoken-titel"><HwTokenSettings /></section>{/key}
          <section class="card" aria-labelledby="erneuern-titel"><RotateKeySettings onrotated={() => (tokenGen += 1)} /></section>
          <section class="card">
            <h2>Automatische Sperre</h2>
            <p class="hint">Der Tresor wird außerdem gesperrt, sobald das System gesperrt wird oder in den Ruhezustand geht.</p>
            <form onsubmit={(e) => { e.preventDefault(); run(() => api.setAutoLockMinutes(autoLockMinutes), "Sperrzeit gespeichert."); }}>
              <label>Sperren nach Inaktivität (Minuten)
                <input type="number" min="1" max="1440" step="1" bind:value={autoLockMinutes} required />
              </label>
              <button type="submit" disabled={busy}>Speichern</button>
            </form>
          </section>

          <section class="card">
            <h2>Master-Passwort ändern</h2>
            <p class="hint">Schützt den Tresor mit allen Nachrichten, Entwürfen und privaten Schlüsseln. Es lässt sich nicht wiederherstellen; mit einer Sicherung bleiben Schlüssel und Entwürfe trotzdem erhalten.</p>
            <form onsubmit={(e) => { e.preventDefault(); changePassword(); }}>
              <label>Aktuelles Passwort
                <input type="password" autocomplete="current-password" bind:value={oldPassword} required />
              </label>
              <label>Neues Passwort
                <input type="password" autocomplete="new-password" bind:value={newPassword} required minlength={api.MIN_PASSWORD_CHARS} />
              </label>
              <label>Neues Passwort wiederholen
                <input type="password" autocomplete="new-password" bind:value={newConfirm} required />
              </label>
              <label class="check">
                <input type="checkbox" bind:checked={rotateOnChange} aria-describedby="pw-erneuern-hinweis" data-testid="passwort-erneuern" />
                Datenschlüssel erneuern
              </label>
              <p class="hint" id="pw-erneuern-hinweis">Widerruft das alte Passwort auch gegenüber alten Kopien der Kopfdatei. Der Tresor wird neu verschlüsselt; Hardware-Token müssen danach neu eingerichtet werden.</p>
              <button type="submit" disabled={busy}>Passwort ändern</button>
            </form>
          </section>
          {#if error}<p class="error" role="alert">{error}</p>{/if}
          {#if info}<p class="info" role="status">{info}</p>{/if}
        </div>
      {:else}
        <div class="cards">
          <section>
            <h2 id="theme-title">Erscheinungsbild</h2>
            <p class="hint">„System“ folgt der Einstellung des Betriebssystems und wechselt sofort mit. Hell und Dunkel gelten unabhängig davon.</p>
            <div class="themes" role="radiogroup" aria-labelledby="theme-title">
              {#each THEME_PREFS as t (t)}
                <label class="theme" class:sel={prefs.theme === t}>
                  <input type="radio" name="theme" value={t} checked={prefs.theme === t} onchange={() => prefs.setTheme(t)} data-testid={`theme-${t}`} />
                  <span class="preview p-{t}" aria-hidden="true"><span class="a"></span><span class="b"></span></span>
                  <span class="name">{themeLabel[t]}{#if t === "system"}<small>Standard</small>{/if}</span>
                </label>
              {/each}
            </div>
          </section>
          <section>
            <h2>Tastenkürzel</h2>
            <dl class="keys">
              <dt><kbd>Strg/⌘</kbd> <kbd>⇧</kbd> <kbd>M</kbd></dt>
              <dd>Lesebereich ein- oder ausblenden</dd>
              <dt><kbd>←</kbd> <kbd>→</kbd></dt>
              <dd>Breite der Nachrichtenliste am fokussierten Trenngriff ändern (mit Umschalt in größeren Schritten)</dd>
              <dt><kbd>Doppelklick</kbd></dt>
              <dd>auf den Trenngriff: Standardbreite</dd>
              <dt><kbd>↑</kbd> <kbd>↓</kbd></dt>
              <dd>Vorherige oder nächste Nachricht</dd>
              <dt><kbd>Strg/⌘</kbd> <kbd>A</kbd></dt>
              <dd>In der Nachrichtenliste: alle Nachrichten auswählen (<kbd>Esc</kbd> hebt die Auswahl auf)</dd>
            </dl>
          </section>
          <section class="card" aria-labelledby="lesen-titel"><ReadSettings /></section>
          <section class="card" aria-labelledby="nachrichten-titel"><HtmlDefaultSettings /></section>
          <section class="card" aria-labelledby="markiert-titel"><FlagColorSettings /></section>
          <section class="card" aria-labelledby="konversationen-titel"><ConversationSettings /></section>
          <section class="card" aria-labelledby="labels-titel"><LabelSettings /></section>
        </div>
      {/if}
    </div>
    <footer class="footer" data-testid="einstellungen-fuss">
      <span>Secure Mailclient</span>
      {#if versionText}<span class="ver" data-testid="version">{versionText}</span>{/if}
    </footer>
  </div>
</div>

<style>
  .footer {
    flex: none;
    display: flex;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-6);
    border-top: 1px solid var(--line);
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .footer .ver {
    font-variant-numeric: tabular-nums;
    user-select: text;
  }
  /* Der Dialog ist nie höher als das Fenster (abzüglich Rand) und höchstens
   * 760 px hoch. Reiterleiste fest, nur der Inhalt scrollt im Dialog –
   * für alle Seiten, beide Erscheinungsbilder und jede Fenstergröße. */
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 20;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--sp-4);
  }
  .dialog {
    width: min(860px, 100%);
    height: min(760px, 100%);
    max-height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-content);
    border-radius: var(--radius-l);
    box-shadow: var(--shadow-dialog);
    overflow: hidden;
  }
  .tabs {
    position: relative;
    flex: none;
    display: flex;
    justify-content: center;
    overflow-x: auto;
    gap: var(--sp-1);
    padding: var(--sp-3);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  .tab {
    all: unset;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    min-width: 80px;
    padding: 6px 10px;
    box-sizing: border-box;
    border-radius: var(--radius-s);
    color: var(--text-2);
    font-size: var(--fs-xs);
    cursor: pointer;
    white-space: nowrap;
  }
  .tab:hover {
    background: var(--bg-hover);
  }
  .tab[aria-selected="true"] {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .tab:focus-visible {
    outline: 2px solid var(--focus);
  }
  .close {
    position: absolute;
    right: var(--sp-3);
    top: var(--sp-3);
  }
  /* Spalte, damit Master-Detail-Seiten (Konten, Kalender & Kontakte) die
   * volle Höhe füllen: die graue Liste reicht bis zum Fuß. */
  /* Auswahllisten in allen Reitern: unter ihrer Beschriftung, einheitlich
   * breit, nie direkt hinter dem Text (Feature 20). */
  .panel :global(label > select) {
    display: block;
    width: 100%;
    max-width: var(--field-w);
  }
  .panel {
    flex: 1 1 auto;
    min-height: 0;
    overflow: auto;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
  }
  .calview {
    flex: none;
    padding: var(--sp-3) var(--sp-5);
    border-bottom: 1px solid var(--line);
  }
  .cards {
    padding: var(--sp-5) var(--sp-6) var(--sp-6);
    display: grid;
    gap: var(--sp-4);
  }
  .card {
    border: 1px solid var(--line);
    border-radius: var(--radius-l);
    padding: var(--sp-4);
  }
  .card h2 {
    margin: 0;
  }
  .card form {
    margin-top: var(--sp-3);
    max-width: 420px;
  }
  .themes {
    display: flex;
    gap: var(--sp-4);
    flex-wrap: wrap;
    margin-top: var(--sp-3);
  }
  .theme {
    width: 160px;
    display: grid;
    gap: var(--sp-2);
    justify-items: center;
    color: var(--text);
    font-size: var(--fs-base);
    cursor: pointer;
  }
  .theme input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .preview {
    width: 160px;
    height: 96px;
    border-radius: var(--radius-m);
    border: 1px solid var(--line);
    overflow: hidden;
    display: grid;
    grid-template-columns: 30% 70%;
  }
  .theme.sel .preview {
    outline: 3px solid var(--accent);
    outline-offset: 2px;
  }
  .theme:focus-within .preview {
    outline: 3px solid var(--focus);
    outline-offset: 2px;
  }
  .p-light .a {
    background: #f2f2f7;
  }
  .p-light .b {
    background: #ffffff;
  }
  .p-dark .a {
    background: #1e1e20;
  }
  .p-dark .b {
    background: #28282a;
  }
  .p-system .a {
    background: linear-gradient(135deg, #f2f2f7 50%, #1e1e20 50%);
  }
  .p-system .b {
    background: linear-gradient(135deg, #ffffff 50%, #28282a 50%);
  }
  .preview .b {
    position: relative;
  }
  .preview .b::before {
    content: "";
    position: absolute;
    left: 10px;
    right: 14px;
    top: 14px;
    height: 7px;
    border-radius: 4px;
    background: #0a84ff;
  }
  .preview .b::after {
    content: "";
    position: absolute;
    left: 10px;
    right: 30px;
    top: 30px;
    height: 5px;
    border-radius: 3px;
    background: #8e8e93;
    opacity: 0.55;
    box-shadow: 0 12px 0 #8e8e93, 0 24px 0 #8e8e93;
  }
  .name {
    display: grid;
    justify-items: center;
    font-weight: 500;
  }
  .name small {
    font-weight: 400;
    color: var(--text-2);
    font-size: var(--fs-xs);
  }
  .keys {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-2) var(--sp-4);
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-s);
  }
  .keys dd {
    margin: 0;
    color: var(--text-2);
  }
  kbd {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    padding: 1px 6px;
    border: 1px solid var(--line-strong);
    border-bottom-width: 2px;
    border-radius: 4px;
    background: var(--bg-content);
  }
  /* #176: Haken „Datenschlüssel erneuern“ in einer Zeile. */
  label.check {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: var(--sp-2);
  }
</style>
