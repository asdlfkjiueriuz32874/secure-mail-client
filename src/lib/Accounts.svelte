<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";

  let accounts = $state<api.Account[]>([]);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let showForm = $state(false);
  // Löschen in zwei Schritten (kein Browser-Dialog in der WebView).
  let confirmDelete = $state<string | null>(null);

  const empty = (): api.AccountInput => ({
    name: "",
    email: "",
    username: "",
    imapHost: "",
    imapPort: 993,
    imapSecurity: "tls",
    smtpHost: "",
    smtpPort: 465,
    smtpSecurity: "tls",
  });
  let form = $state<api.AccountInput>(empty());
  let password = $state("");

  async function load() {
    try {
      accounts = await api.listAccounts();
    } catch (e) {
      error = api.errorText(e);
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
    }
  }

  const add = () =>
    run(async () => {
      try {
        const r = await api.addAccount($state.snapshot(form), password);
        info = r.credentialsPersistent
          ? `Konto „${r.account.name}“ angelegt. Das Passwort liegt im Schlüsselbund des Systems.`
          : `Konto „${r.account.name}“ angelegt. Kein Schlüsselbund verfügbar: Das Passwort gilt nur bis zur nächsten Sperre.`;
        form = empty();
        showForm = false;
        await load();
      } finally {
        password = "";
      }
    });

  const test = (a: api.Account) =>
    run(async () => {
      await api.testAccount(a.id);
      info = `Verbindung zu „${a.name}“ erfolgreich.`;
    });

  const remove = (a: api.Account) =>
    run(async () => {
      confirmDelete = null;
      await api.deleteAccount(a.id);
      info = `Konto „${a.name}“ gelöscht.`;
      await load();
    });

  function securityChanged(kind: "imap" | "smtp") {
    if (kind === "imap") form.imapPort = api.defaultPort.imap[form.imapSecurity];
    else form.smtpPort = api.defaultPort.smtp[form.smtpSecurity];
  }

  onMount(load);
</script>

<section>
  <div class="row">
    <h2>Konten</h2>
    {#if !showForm}
      <button type="button" onclick={() => (showForm = true)} disabled={busy}>Konto hinzufügen</button>
    {/if}
  </div>

  {#if accounts.length === 0 && !showForm}
    <p class="hint">Noch kein Konto eingerichtet.</p>
  {/if}

  <ul class="accounts">
    {#each accounts as a (a.id)}
      <li>
        <div>
          <strong>{a.name}</strong><br />
          <span class="hint">{a.email} · IMAP {a.imapHost}:{a.imapPort} · SMTP {a.smtpHost}:{a.smtpPort}</span>
        </div>
        <div class="actions">
          <button type="button" class="secondary" onclick={() => test(a)} disabled={busy}>Testen</button>
          {#if confirmDelete === a.id}
            <button type="button" class="danger" onclick={() => remove(a)} disabled={busy}>Konto und lokale Daten löschen</button>
            <button type="button" class="secondary" onclick={() => (confirmDelete = null)}>Abbrechen</button>
          {:else}
            <button type="button" class="danger" onclick={() => (confirmDelete = a.id)} disabled={busy}>Löschen</button>
          {/if}
        </div>
      </li>
    {/each}
  </ul>

  {#if showForm}
    <form onsubmit={(e) => { e.preventDefault(); add(); }}>
      <label>Name des Kontos <input bind:value={form.name} required maxlength="100" /></label>
      <label>E-Mail-Adresse <input type="email" bind:value={form.email} required /></label>
      <label>Benutzername <input bind:value={form.username} required autocomplete="username" /></label>
      <label>Passwort <input type="password" bind:value={password} required autocomplete="current-password" /></label>

      <fieldset>
        <legend>Posteingang (IMAP)</legend>
        <label>Server <input bind:value={form.imapHost} required placeholder="imap.example.org" /></label>
        <div class="pair">
          <label>Verschlüsselung
            <select bind:value={form.imapSecurity} onchange={() => securityChanged("imap")}>
              <option value="tls">SSL/TLS (empfohlen)</option>
              <option value="starttls">STARTTLS</option>
            </select>
          </label>
          <label>Port <input type="number" min="1" max="65535" bind:value={form.imapPort} required /></label>
        </div>
      </fieldset>

      <fieldset>
        <legend>Postausgang (SMTP)</legend>
        <label>Server <input bind:value={form.smtpHost} required placeholder="smtp.example.org" /></label>
        <div class="pair">
          <label>Verschlüsselung
            <select bind:value={form.smtpSecurity} onchange={() => securityChanged("smtp")}>
              <option value="tls">SSL/TLS (empfohlen)</option>
              <option value="starttls">STARTTLS</option>
            </select>
          </label>
          <label>Port <input type="number" min="1" max="65535" bind:value={form.smtpPort} required /></label>
        </div>
      </fieldset>

      <p class="hint">
        Vor dem Speichern meldet sich die App bei beiden Servern an. Unverschlüsselte Verbindungen,
        ungültige Zertifikate und Anbieter mit OAuth-Pflicht werden abgelehnt.
      </p>
      <div class="actions">
        <button type="submit" disabled={busy}>{busy ? "Verbindung wird geprüft …" : "Prüfen und speichern"}</button>
        <button type="button" class="secondary" onclick={() => { showForm = false; password = ""; }} disabled={busy}>Abbrechen</button>
      </div>
    </form>
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
</section>
