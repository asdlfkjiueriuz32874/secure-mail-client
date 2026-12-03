<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";

  let accounts = $state<api.Account[]>([]);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let showForm = $state(false);
  // Löschen in zwei Schritten (kein Browser-Dialog in der WebView), mit Umfang.
  let confirmDelete = $state<string | null>(null);
  let summary = $state<api.DeletionSummary | null>(null);
  // Bearbeiten: Konto, dessen Daten im Formular stehen.
  let editing = $state<api.Account | null>(null);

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

  function startEdit(a: api.Account) {
    editing = a;
    form = {
      name: a.name,
      email: a.email,
      username: a.username,
      imapHost: a.imapHost,
      imapPort: a.imapPort,
      imapSecurity: a.imapSecurity,
      smtpHost: a.smtpHost,
      smtpPort: a.smtpPort,
      smtpSecurity: a.smtpSecurity,
    };
    password = "";
    showForm = true;
  }

  function closeForm() {
    showForm = false;
    editing = null;
    password = "";
    form = empty();
  }

  const sameHost = (x: string, y: string) => x.trim().toLowerCase() === y.trim().toLowerCase();
  // Neues Ziel: Passwort nötig; neues IMAP-Ziel: lokale Nachrichten werden neu geladen.
  const imapTarget = $derived(
    !!editing &&
      (!sameHost(form.imapHost, editing.imapHost) || form.imapPort !== editing.imapPort || form.username.trim() !== editing.username),
  );
  const smtpTarget = $derived(
    !!editing &&
      (!sameHost(form.smtpHost, editing.smtpHost) || form.smtpPort !== editing.smtpPort || form.username.trim() !== editing.username),
  );
  const needPassword = $derived(!editing || imapTarget || smtpTarget);

  const save = () => (editing ? update(editing) : add());

  const update = (a: api.Account) =>
    run(async () => {
      try {
        const r = await api.updateAccount(a.id, $state.snapshot(form), password || null);
        info = `Konto „${r.name}“ gespeichert.`;
        closeForm();
        await load();
      } finally {
        password = "";
      }
    });

  const askDelete = (a: api.Account) =>
    run(async () => {
      summary = await api.accountDeletionSummary(a.id);
      confirmDelete = a.id;
    });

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
      summary = null;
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
          <button type="button" class="secondary" onclick={() => startEdit(a)} disabled={busy || showForm}>Bearbeiten</button>
          {#if confirmDelete === a.id}
            <button type="button" class="danger" onclick={() => remove(a)} disabled={busy}>Konto und lokale Daten löschen</button>
            <button type="button" class="secondary" onclick={() => { confirmDelete = null; summary = null; }}>Abbrechen</button>
          {:else}
            <button type="button" class="danger" onclick={() => askDelete(a)} disabled={busy}>Löschen …</button>
          {/if}
        </div>
        {#if confirmDelete === a.id && summary}
          <div class="summary" data-testid="loesch-umfang">
            <p>Gelöscht werden auf diesem Gerät:</p>
            <ul>
              <li>{summary.messages} lokal gespeicherte Nachrichten (auf dem Server bleiben sie erhalten)</li>
              <li>{summary.drafts} Entwürfe</li>
              <li>{summary.outboxUnsent} nicht gesendete Nachrichten im Postausgang</li>
              <li>das gespeicherte Passwort im Schlüsselbund</li>
              {#if summary.secretKeys > 0}
                <li class="warn" data-testid="loesch-schluessel">
                  {summary.secretKeys} private OpenPGP-Schlüssel. Ohne eigene Sicherung lassen sich damit
                  verschlüsselte Nachrichten danach nicht mehr lesen.
                </li>
              {/if}
            </ul>
          </div>
        {/if}
      </li>
    {/each}
  </ul>

  {#if showForm}
    <form onsubmit={(e) => { e.preventDefault(); save(); }}>
      <h3>{editing ? `Konto „${editing.name}“ bearbeiten` : "Neues Konto"}</h3>
      <label>Name des Kontos <input bind:value={form.name} required maxlength="100" /></label>
      <label>E-Mail-Adresse <input type="email" bind:value={form.email} required /></label>
      <label>Benutzername <input bind:value={form.username} required autocomplete="username" /></label>
      <label>Passwort
        <input type="password" bind:value={password} required={needPassword} autocomplete="current-password" data-testid="passwort" />
      </label>
      {#if editing}
        <p class="hint">
          {#if needPassword}
            Server, Port oder Benutzername geändert: Bitte das Passwort erneut eingeben. Ein gespeichertes
            Passwort wird nie an einen anderen Server geschickt.
          {:else}
            Nur ausfüllen, wenn sich das Passwort geändert hat.
          {/if}
        </p>
      {/if}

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

      {#if imapTarget}
        <p class="warning" data-testid="neues-postfach">
          Neuer IMAP-Server oder Benutzername: Die lokal gespeicherten Nachrichten dieses Kontos werden
          verworfen und beim nächsten Abgleich vom neuen Postfach geladen.
        </p>
      {/if}
      <p class="hint">
        Vor dem Speichern meldet sich die App bei beiden Servern an. Unverschlüsselte Verbindungen,
        ungültige Zertifikate und Anbieter mit OAuth-Pflicht werden abgelehnt.
      </p>
      <div class="actions">
        <button type="submit" disabled={busy}>{busy ? "Verbindung wird geprüft …" : "Prüfen und speichern"}</button>
        <button type="button" class="secondary" onclick={closeForm} disabled={busy}>Abbrechen</button>
      </div>
    </form>
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
</section>

<style>
  h3 {
    margin: 0;
    font-size: 1rem;
  }
  .warning {
    margin: 0;
    padding: 0.4rem 0.6rem;
    border-left: 3px solid #b26a00;
    background: #fff6e5;
    color: #5a3a00;
  }
  .summary {
    font-size: 0.9rem;
    padding: 0.3rem 0.6rem;
    border-left: 3px solid #b3261e;
  }
  .summary p {
    margin: 0 0 0.2rem;
  }
  .summary ul {
    margin: 0;
    padding-left: 1.1rem;
  }
  .summary li.warn {
    color: #b3261e;
    font-weight: 600;
  }
</style>
