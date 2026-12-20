<script lang="ts">
  // Einstellungen → Sicherheit → Hardware-Token (FIDO2 mit PIN).
  // Einrichten und Entfernen verlangen das Master-Passwort; die PIN des
  // Tokens ist Pflicht. Das Master-Passwort bleibt immer gültig.
  import { onMount } from "svelte";
  import * as api from "./api";
  import Icon from "./Icon.svelte";

  let factors = $state<api.HwTokenInfo[]>([]);
  let present = $state<string[]>([]);
  // Windows: Gerätewahl, PIN und Berührung im Systemdialog.
  let systemDialog = $state(false);
  let label = $state("");
  let password = $state("");
  let pin = $state("");
  let removeId = $state<string | null>(null);
  let removePassword = $state("");
  // #176: Beim Entfernen den Datenschlüssel erneuern (Standard an).
  let removeRotate = $state(true);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  async function load() {
    try {
      const s = await api.hwtokenStatus();
      factors = s.factors;
      present = s.present;
      systemDialog = s.systemDialog;
    } catch (e) {
      error = api.errorText(e);
    }
  }
  onMount(load);

  async function add(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = "";
    info = "";
    try {
      const f = await api.hwtokenAdd(password, pin, label);
      info = `„${f.label}“ eingerichtet. Der Tresor lässt sich jetzt auch mit diesem Token entsperren.`;
      label = "";
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      password = "";
      pin = "";
      busy = false;
    }
  }

  async function remove(e: SubmitEvent) {
    e.preventDefault();
    if (!removeId) return;
    busy = true;
    error = "";
    info = "";
    try {
      const pw = removePassword;
      await api.hwtokenRemove(pw, removeId);
      info = "Token entfernt.";
      // #176: Entfernen widerruft nur zuverlässig mit neuem Datenschlüssel.
      if (removeRotate) {
        try {
          await api.vaultRotateKey(pw);
          info = "Token entfernt und Datenschlüssel erneuert. Weitere Hardware-Token bitte neu einrichten.";
        } catch (err) {
          error = `Token entfernt, Datenschlüssel aber nicht erneuert: ${api.errorText(err)}`;
          info = "";
        }
      }
      removeId = null;
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      removePassword = "";
      busy = false;
    }
  }
</script>

<h2 id="hwtoken-titel">Hardware-Token (FIDO2)</h2>
<p class="hint">
  Ein FIDO2-Token mit hmac-secret (z. B. Token2, YubiKey, Nitrokey) entsperrt den Tresor zusätzlich zum
  Master-Passwort. Die PIN des Tokens ist dabei immer nötig. Das Master-Passwort bleibt gültig.
</p>

{#if factors.length > 0}
  <ul class="list" aria-label="Eingerichtete Token" data-testid="token-liste">
    {#each factors as f (f.id)}
      <li>
        <Icon name="key" size="s" />
        <span class="name">{f.label}</span>
        {#if removeId === f.id}
          <form class="inline" onsubmit={remove}>
            <label>Master-Passwort
              <input type="password" autocomplete="current-password" bind:value={removePassword} required data-testid="token-entfernen-passwort" />
            </label>
            <label class="check" title="Widerruft auch alte Kopien der Kopfdatei mit Antworten dieses Tokens; alle Token müssen danach neu eingerichtet werden.">
              <input type="checkbox" bind:checked={removeRotate} data-testid="token-entfernen-erneuern" />
              Datenschlüssel erneuern (alle Token neu einrichten)
            </label>
            <button type="submit" class="danger small" disabled={busy}>Entfernen</button>
            <button type="button" class="secondary small" onclick={() => { removeId = null; removePassword = ""; }}>Abbrechen</button>
          </form>
        {:else}
          <button type="button" class="link" onclick={() => (removeId = f.id)} aria-label={`Token ${f.label} entfernen`}>Entfernen …</button>
        {/if}
      </li>
    {/each}
  </ul>
{/if}

<form class="add" onsubmit={add} data-testid="token-einrichten">
  <h3>Token einrichten</h3>
  <p class="hint" data-testid="token-geraet">
    {systemDialog
      ? "Windows führt durch die Einrichtung: Token wählen, PIN eingeben (oder festlegen), Token berühren."
      : present.length === 0
        ? "Kein Token erkannt. Bitte einen FIDO2-Token anstecken."
        : present.length > 1
          ? "Mehrere Token erkannt. Bitte nur einen anstecken."
          : `Erkannt: ${present[0] || "FIDO2-Token"}`}
  </p>
  <label>Name
    <input bind:value={label} maxlength="60" required placeholder="z. B. Token2 Büro" data-testid="token-name" />
  </label>
  <label>Master-Passwort
    <input type="password" autocomplete="current-password" bind:value={password} required data-testid="token-passwort" />
  </label>
  {#if systemDialog}
    <p class="hint">Die PIN ist Pflicht; Windows fragt sie zweimal ab (Einrichten und Prüfen).</p>
  {:else}
    <label>PIN des Tokens
      <input type="password" autocomplete="off" bind:value={pin} required minlength="4" maxlength="63" aria-describedby="token-pin-hinweis" data-testid="token-pin-neu" />
    </label>
    <p class="hint" id="token-pin-hinweis">Ohne gesetzte PIN lässt sich der Token nicht einrichten. Beim Einrichten den Token zweimal berühren.</p>
  {/if}
  <div class="actions">
    <button type="submit" disabled={busy}>{busy ? (systemDialog ? "Bitte im Windows-Fenster bestätigen …" : "Bitte Token berühren …") : "Einrichten"}</button>
    <button type="button" class="secondary" onclick={load} disabled={busy}>Erneut suchen</button>
  </div>
</form>
{#if info}<p class="info" role="status">{info}</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  h3 {
    margin: 0;
    font-size: var(--fs-base);
  }
  .hint {
    margin: 0;
  }
  .list {
    list-style: none;
    margin: var(--sp-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--sp-2);
  }
  .list li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }
  .name {
    font-weight: 500;
  }
  .inline {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-2);
    width: 100%;
  }
  .add {
    display: grid;
    gap: var(--sp-2);
    margin-top: var(--sp-4);
    padding-top: var(--sp-3);
    border-top: 1px solid var(--line);
    max-width: 520px;
  }
  .add input {
    max-width: var(--field-w);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  /* #176: Haken „Datenschlüssel erneuern“ in einer Zeile. */
  label.check {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: var(--sp-2);
  }
</style>
