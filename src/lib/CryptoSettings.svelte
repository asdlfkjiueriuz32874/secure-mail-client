<script lang="ts">
  // Einstellungen → Sicherheit: automatisch verschlüsseln und
  // verschlüsselte Nachrichten durchsuchbar machen (Entscheidung des
  // Inhabers, Standard aus; Abschalten löscht Kopien und Index).
  import { onMount } from "svelte";
  import * as api from "./api";

  let prefs = $state<api.CryptoPrefs | null>(null);
  let confirmOff = $state(false);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  // Autocrypt-Kopfzeile beim Senden (Standard an).
  let autocrypt = $state<boolean | null>(null);
  async function setAutocrypt(on: boolean) {
    busy = true;
    error = "";
    info = "";
    try {
      await api.autocryptSet(on);
      autocrypt = on;
      info = "Gespeichert.";
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  onMount(async () => {
    try {
      prefs = await api.cryptoPreferencesGet();
    } catch (e) {
      error = api.errorText(e);
    }
    try {
      autocrypt = await api.autocryptGet();
    } catch (e) {
      error = api.errorText(e);
    }
  });

  async function save(autoEncrypt: boolean, searchEncrypted: boolean, done: string) {
    busy = true;
    error = "";
    info = "";
    try {
      prefs = await api.cryptoPreferencesSet(autoEncrypt, searchEncrypted);
      info = done;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
      confirmOff = false;
    }
  }

  function toggleSearch(on: boolean) {
    if (!prefs) return;
    if (!on) {
      // Abschalten löscht Daten: erst bestätigen.
      confirmOff = true;
      return;
    }
    void save(prefs.autoEncrypt, true, "Verschlüsselte Nachrichten werden im Hintergrund durchsuchbar gemacht.");
  }
</script>

<div class="krypto">
  <h2 id="krypto-titel">Verschlüsselung</h2>
  {#if prefs}
    <label class="check">
      <input
        type="checkbox"
        checked={prefs.autoEncrypt}
        disabled={busy}
        onchange={(e) => save(e.currentTarget.checked, prefs!.searchEncrypted, "Gespeichert.")}
        data-testid="auto-verschluesseln"
      />
      Automatisch verschlüsseln, wenn Schlüssel vorhanden
    </label>
    <p class="hint">
      Haben alle Empfänger (auch Bcc) einen gültigen Schlüssel, ist „Verschlüsseln“ im Schreibfenster vorgewählt.
      Fehlt einer, zeigt das Schreibfenster die betroffenen Adressen vor dem Senden. Antworten auf und
      Weiterleitungen von verschlüsselten Nachrichten gehen immer nur verschlüsselt.
    </p>

    <label class="check">
      <input
        type="checkbox"
        checked={prefs.searchEncrypted && !confirmOff}
        disabled={busy}
        onchange={(e) => toggleSearch(e.currentTarget.checked)}
        data-testid="suche-verschluesselt"
      />
      Verschlüsselte Nachrichten durchsuchbar machen
    </label>
    <p class="hint">
      Nach dem Entschlüsseln liegen Betreff und Text zusätzlich als Kopie im verschlüsselten Tresor und im
      Suchindex. Die Kopie wird mit der Nachricht gelöscht. Ausschalten löscht alle Kopien und ihre
      Indexeinträge.
      {#if prefs.searchEncrypted && prefs.pendingCopies > 0}
        Noch {prefs.pendingCopies} Nachrichten ausstehend.
      {/if}
    </p>
    {#if autocrypt !== null}
      <label class="check">
        <input
          type="checkbox"
          checked={autocrypt}
          disabled={busy}
          onchange={(e) => setAutocrypt(e.currentTarget.checked)}
          data-testid="autocrypt-senden"
        />
        Eigenen öffentlichen Schlüssel mitsenden (Autocrypt)
      </label>
      <p class="hint">
        Gesendete Nachrichten enthalten den eigenen öffentlichen Schlüssel als Kopfzeile, damit Empfänger
        verschlüsselt antworten können. Schlüssel, die andere so anbieten, übernimmt die App nie von selbst:
        Die Nachricht zeigt das Angebot, übernommen wird erst nach Prüfung und nie anstelle eines vorhandenen
        Schlüssels.
      </p>
    {/if}
    {#if confirmOff}
      <div class="warning" role="alertdialog" aria-label="Durchsuchbarkeit abschalten" data-testid="suche-aus-bestaetigen">
        <p>Alle entschlüsselten Kopien und ihre Einträge im Suchindex werden gelöscht. Verschlüsselte Nachrichten sind dann nur noch über Absender und Empfänger auffindbar.</p>
        <div class="actions">
          <button type="button" class="small danger" disabled={busy} onclick={() => save(prefs!.autoEncrypt, false, "Kopien und Index gelöscht.")}>Abschalten und löschen</button>
          <button type="button" class="small secondary" onclick={() => (confirmOff = false)}>Abbrechen</button>
        </div>
      </div>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
</div>

<style>
  .krypto {
    display: grid;
    gap: var(--sp-1);
  }
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
  .hint {
    margin: 0 0 var(--sp-2);
  }
  .warning p {
    margin: 0 0 var(--sp-2);
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
  }
</style>
