<script lang="ts">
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
  let savedUrl = $state("");
  let status = $state<api.RelayStatus | null>(null);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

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

  function save(e: SubmitEvent) {
    e.preventDefault();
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
      "Gespeichert.",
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
      <input type="checkbox" bind:checked={enabled} data-testid="relay-enabled" />
      Alle Verbindungen über den Relay leiten
    </label>
    <label>Adresse
      <input
        type="text"
        inputmode="url"
        bind:value={url}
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
    <label>Token (PIN)
      <input
        type="password"
        bind:value={token}
        autocomplete="off"
        placeholder={keepsToken ? "gespeichert – leer lassen zum Behalten" : ""}
        aria-describedby="relay-token-hint"
        data-testid="relay-token"
      />
    </label>
    <p class="hint" id="relay-token-hint">
      Das Token gibt der Relay-Betreiber aus („smc-relay token -name …“, mindestens 20 Zeichen).
    </p>
    <label>Schlüssel-Pin (optional, SHA-256 des Serverschlüssels)
      <input type="text" bind:value={pin} autocomplete="off" spellcheck="false" data-testid="relay-pin" />
    </label>
    {#if hasToken && !tokenStored}
      <p class="hint">Kein Schlüsselbund verfügbar: Das Token gilt nur bis zum Beenden der App.</p>
    {/if}
    <div class="actions">
      <button type="submit" disabled={busy}>Speichern</button>
      <button
        type="button"
        class="secondary"
        disabled={busy || status?.state === "off"}
        onclick={() => run(api.relayProbe, "Geprüft.")}>Jetzt prüfen</button
      >
      {#if tokenStored}
        <button
          type="button"
          class="secondary"
          disabled={busy}
          onclick={() => run(api.relayForgetToken, "Token entfernt.")}>Token entfernen</button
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
{#if info}<p class="info" role="status">{info}</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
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
