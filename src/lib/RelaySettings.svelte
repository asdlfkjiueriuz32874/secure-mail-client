<script lang="ts">
  import WipeLimitSettings from "./WipeLimitSettings.svelte";
  // Einstellungen → Relay: WSS-Tunnel für alle Verbindungen (Standard aus).
  // Das Token geht nur zum Kern (Schlüsselbund) und kommt nie zurück.
  // Ist der Relay eingeschaltet und nicht erreichbar, verbindet die App
  // gar nicht – auch nicht direkt.
  import { onMount } from "svelte";
  import * as api from "./api";

  let loaded = $state(false);
  let enabled = $state(false);
  let url = $state("");
  let pin = $state("");
  let token = $state("");
  let hasToken = $state(false);
  let tokenStored = $state(false);
  // #142: nach angewendeter Konfiguration vom Relay festgelegt.
  let locked = $state(false);
  let savedUrl = $state("");
  let status = $state<api.RelayStatus | null>(null);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  // Remote-Wipe-Protokoll (Feature 40), neueste zuerst.
  let wipeLog = $state<api.WipeRecord[]>([]);
  const wipeDate = (at: number) =>
    new Date(at * 1000).toLocaleString("de-DE", { dateStyle: "medium", timeStyle: "short" });

  // Ein gespeichertes Token gilt nur für die Adresse, unter der es abgelegt wurde.
  const keepsToken = $derived(hasToken && url.trim() === savedUrl.trim());

  const STATE: Record<api.RelayState, string> = {
    off: "Kein Relay: Verbindungen gehen direkt zum Server.",
    unknown: "Der Relay wird geprüft.",
    connected: "Verbunden. Alle Verbindungen laufen über den Relay.",
    disconnected: "Getrennt. Es werden keine Verbindungen aufgebaut.",
  };

  async function load() {
    const s = await api.relayGet();
    enabled = s.enabled;
    url = s.url;
    savedUrl = s.url;
    pin = s.pin ?? "";
    hasToken = s.hasToken;
    tokenStored = s.tokenStored;
    locked = s.locked === true;
    if (locked) enabled = true;
    token = "";
  }

  onMount(async () => {
    // Das Formular erscheint auch, wenn das Laden scheitert: Eingabe bleibt möglich.
    try {
      await load();
      status = await api.relayStatus();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      loaded = true;
    }
    // Protokoll unabhängig vom Rest; fehlt es, bleibt die Liste leer.
    wipeLog = await Promise.resolve()
      .then(() => api.relayWipeLog())
      .then((l) => (Array.isArray(l) ? l : []))
      .catch(() => []);
  });

  async function run(f: () => Promise<api.RelayStatus>, done: string) {
    busy = true;
    error = "";
    info = "";
    try {
      status = await f();
      await load();
      info = done;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  // Konfiguration vom Relay: Laden → Vorschau → Anwenden → Neustart.
  let preview = $state<api.RelayConfigPreview | null>(null);
  let report = $state<api.RelayConfigReport | null>(null);
  let cfgBusy = $state(false);
  const failed = $derived(report?.entries.filter((e) => !e.ok) ?? []);

  async function fetchConfig() {
    cfgBusy = true;
    error = "";
    info = "";
    preview = null;
    report = null;
    try {
      preview = await api.relayConfigFetch();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      cfgBusy = false;
    }
  }

  async function applyConfig() {
    cfgBusy = true;
    error = "";
    try {
      report = await api.relayConfigApply();
      preview = null;
      if (report.entries.every((e) => e.ok)) {
        info = "Konfiguration übernommen. Die App startet neu …";
        await api.appRestart();
      }
    } catch (e) {
      error = api.errorText(e);
    } finally {
      cfgBusy = false;
    }
  }

  function save(e: SubmitEvent) {
    e.preventDefault();
    // #169: Festgelegt ist nur ein neues Token änderbar; der Kern prüft es
    // beim Relay, bevor er es übernimmt.
    if (locked && token.trim() === "") {
      error = "Bitte ein neues Token angeben. Das bisherige bleibt aktiv, bis der Relay das neue bestätigt.";
      return;
    }
    if (enabled && !keepsToken && token.trim() === "") {
      error = "Bitte das Relay-Token angeben.";
      return;
    }
    void run(
      () =>
        api.relaySet({
          enabled,
          url: url.trim(),
          pin: pin.trim() === "" ? null : pin.trim(),
          token: token.trim() === "" ? null : token.trim(),
        }),
      locked ? "Neues Token vom Relay bestätigt und übernommen." : "Gespeichert.",
    );
  }
</script>

<h2 id="relay-titel">Relay (WSS-Tunnel)</h2>
<p class="hint">
  Alle Verbindungen (IMAP, SMTP, Kalender und Kontakte, Schlüsselsuche, Bilder in HTML-Mails, Meldungen im gesperrten
  Zustand) laufen dann über den Relay. Die Verschlüsselung zum Mail- bzw. DAV-Server endet erst dort; der Relay sieht
  Ziel, Zeit und Datenmenge, aber keine Inhalte und keine Passwörter. Ist der Relay nicht erreichbar, verbindet die App
  nicht – auch nicht direkt.
</p>
{#if loaded}
  <form onsubmit={save}>
    <label class="check">
      <input
        type="checkbox"
        bind:checked={enabled}
        disabled={locked}
        aria-describedby={locked ? "relay-festgelegt" : undefined}
        data-testid="relay-enabled"
      />
      Alle Verbindungen über den Relay leiten
    </label>
    {#if locked}
      <p class="hint" id="relay-festgelegt" data-testid="relay-festgelegt">
        Festgelegt durch die Konfiguration vom Relay: Der Relay lässt sich nicht ausschalten, Adresse und
        Schlüssel-Pin lassen sich nicht ändern und das Token nicht entfernen. Möglich ist nur ein neues Token: Es wird
        erst übernommen, wenn der Relay es bestätigt; bis dahin bleibt das bisherige aktiv.
      </p>
    {/if}
    <label>Adresse
      <input
        type="text"
        inputmode="url"
        bind:value={url}
        readonly={locked}
        placeholder="wss://relay.example.org"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-describedby="relay-url-hint"
        data-testid="relay-url"
      />
    </label>
    <p class="hint" id="relay-url-hint">
      Ohne Pfad gilt /v1/tunnel. Ohne TLS (ws://) nur für einen Relay auf diesem Rechner (127.0.0.1, ::1, localhost).
    </p>
    <label>{locked ? "Neues Token" : "Token (PIN)"}
      <input
        type="password"
        bind:value={token}
        autocomplete="off"
        placeholder={locked ? "nur zum Ersetzen des bisherigen Tokens" : keepsToken ? "gespeichert – leer lassen zum Behalten" : ""}
        aria-describedby="relay-token-hint"
        data-testid="relay-token"
      />
    </label>
    <p class="hint" id="relay-token-hint">
      Das Token gibt der Relay-Betreiber aus („smc-relay token -name …“, mindestens 20 Zeichen).
    </p>
    <label>Schlüssel-Pin (optional, SHA-256 des Serverschlüssels)
      <input type="text" bind:value={pin} readonly={locked} aria-describedby={locked ? "relay-festgelegt" : undefined} autocomplete="off" spellcheck="false" data-testid="relay-pin" />
    </label>
    {#if hasToken && !tokenStored}
      <p class="hint">Kein Schlüsselbund verfügbar: Das Token gilt nur bis zum Beenden der App.</p>
    {/if}
    <div class="actions">
      <button type="submit" disabled={busy} data-testid="relay-speichern">{locked ? (busy ? "Wird beim Relay geprüft …" : "Neues Token prüfen und übernehmen") : "Speichern"}</button>
      <button
        type="button"
        class="secondary"
        disabled={busy || status?.state === "off"}
        onclick={() => run(api.relayProbe, "Geprüft.")}>Jetzt prüfen</button
      >
      {#if tokenStored && locked}
        <!-- #169: sichtbar, aber nicht verfügbar (AGENTS.md 12.13) -->
        <button
          type="button"
          class="secondary"
          aria-disabled="true"
          aria-describedby="relay-festgelegt"
          title="Festgelegt durch die Konfiguration vom Relay"
          onclick={(e) => e.preventDefault()}
          data-testid="relay-token-entfernen">Token entfernen</button
        >
      {:else if tokenStored}
        <button
          type="button"
          class="secondary"
          disabled={busy}
          onclick={() => run(api.relayForgetToken, "Token entfernt.")}
          data-testid="relay-token-entfernen">Token entfernen</button
        >
      {/if}
    </div>
  </form>
  {#if status}
    <p class="state {status.state}" data-testid="relay-state">
      {STATE[status.state]}{#if status.state === "disconnected" && status.error}
        ({status.error}){/if}
    </p>
  {/if}
{/if}
{#if loaded}
  <section class="autocfg" aria-labelledby="autocfg-titel" data-testid="relay-config">
    <h3 id="autocfg-titel">Konfiguration vom Relay</h3>
    <p class="hint">
      Lädt Mailkonten sowie Kalender- und Kontaktserver vom Relay und richtet sie ein. Passwörter kommen in den
      Schlüsselbund. So eingerichtete Einträge sind schreibgeschützt; eigene Konten bleiben unverändert.
    </p>
    {#if !hasToken}
      <p class="hint" data-testid="relay-config-token">Dafür zuerst Adresse und Token speichern.</p>
    {/if}
    <div class="actions">
      <button type="button" class="secondary" disabled={cfgBusy || busy || !hasToken} onclick={fetchConfig} data-testid="relay-config-laden">
        {cfgBusy && !preview ? "Wird geladen …" : "Konfiguration laden"}
      </button>
    </div>
    {#if preview}
      <div class="preview" data-testid="relay-config-vorschau">
        <p>Wird eingerichtet:</p>
        <ul>
          {#each preview.accounts as a (a.id)}
            <li>Mailkonto <b>{a.name}</b> ({a.email}) · IMAP {a.imap} · SMTP {a.smtp}{a.aliases?.length ? ` · Aliase: ${a.aliases.join(", ")}` : ""}{a.exists ? " – wird aktualisiert" : ""}</li>
          {/each}
          {#each preview.dav as d (d.id)}
            <li>Kalender und Kontakte <b>{d.name}</b> ({d.url}){d.exists ? " – wird aktualisiert" : ""}</li>
          {/each}
        </ul>
        {#if preview.released > 0}
          <p class="hint">{preview.released} bisher vom Relay eingerichtete Einträge sind nicht mehr enthalten. Sie bleiben erhalten und sind danach wieder bearbeitbar.</p>
        {/if}
        <p class="hint">Vor dem Speichern meldet sich die App bei jedem Server an. Danach startet sie neu.</p>
        <div class="actions">
          <button type="button" disabled={cfgBusy} onclick={applyConfig} data-testid="relay-config-anwenden">
            {cfgBusy ? "Wird angewendet …" : "Anwenden und neu starten"}
          </button>
          <button type="button" class="secondary" disabled={cfgBusy} onclick={() => (preview = null)}>Abbrechen</button>
        </div>
      </div>
    {/if}
    {#if report && failed.length > 0}
      <div class="preview" role="alert" data-testid="relay-config-fehler">
        <p>Nicht alles konnte eingerichtet werden:</p>
        <ul>
          {#each failed as f (f.kind + f.id)}<li><b>{f.name}</b>: {f.error}</li>{/each}
        </ul>
        <div class="actions">
          <button type="button" onclick={() => api.appRestart()} data-testid="relay-config-neustart">Trotzdem neu starten</button>
        </div>
      </div>
    {/if}
  </section>
{/if}
{#if loaded}
  <section class="autocfg" aria-labelledby="wipe-titel" data-testid="relay-wipe">
    <h3 id="wipe-titel">Remote-Wipe</h3>
    <p class="hint">
      Der Betreiber des Relay kann dieses Gerät anweisen, Konten zu löschen: nur die vom Relay bereitgestellten Konten
      oder alles einschließlich Tresor. Die App fragt beim Entsperren und danach stündlich nach. Angenommen werden nur
      verschlüsselte Anweisungen; jede wird höchstens einmal ausgeführt. Wer den Relay betreibt, ist dafür voll
      vertrauenswürdig.
    </p>
    <WipeLimitSettings />
    {#if wipeLog.length === 0}
      <p class="hint" data-testid="relay-wipe-leer">Bisher kein Remote-Wipe.</p>
    {:else}
      <ul class="wipelog" data-testid="relay-wipe-protokoll">
        {#each wipeLog as w, i (i)}
          <li>
            {#if w.refused}
              {wipeDate(w.at)}: {w.scope === "all" ? "Löschen von allem" : "Löschen der bereitgestellten Konten"} abgelehnt
              (über der eingestellten Grenze)
            {:else if w.complete === undefined && w.id}
              {wipeDate(w.at)}: begonnen, nicht abgeschlossen
            {:else}
              {wipeDate(w.at)}: {w.scope === "all" ? "alles gelöscht" : "bereitgestellte Konten gelöscht"} ({w.accounts}
              Mail, {w.dav} Kalender/Kontakte{w.failed > 0 ? `, ${w.failed} fehlgeschlagen` : ""}){w.complete === false ? " – unvollständig" : ""}
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}
{#if info}<p class="info" role="status">{info}</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  /* Nicht verfügbar, aber sichtbar (AGENTS.md 12.13, #169). */
  button[aria-disabled="true"] {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .autocfg {
    margin-top: var(--sp-5);
    padding-top: var(--sp-4);
    border-top: 1px solid var(--line);
    display: grid;
    gap: var(--sp-2);
  }
  .autocfg h3 {
    margin: 0;
    font-size: var(--fs-base);
  }
  .autocfg .hint {
    margin: 0;
  }
  .wipelog {
    margin: 0;
    padding-left: var(--sp-5);
    display: grid;
    gap: var(--sp-1);
  }
  .preview {
    display: grid;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
    background: var(--bg-field);
  }
  .preview p,
  .preview ul {
    margin: 0;
  }
  .preview ul {
    padding-left: var(--sp-4);
    display: grid;
    gap: var(--sp-1);
    overflow-wrap: anywhere;
  }
  h2 {
    margin: 0 0 var(--sp-2);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    margin-top: var(--sp-3);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  .state {
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .state.connected {
    color: var(--ok);
  }
  .state.disconnected {
    color: var(--danger);
  }
</style>
