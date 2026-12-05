<script lang="ts">
  // Einstellungen → Kalender & Kontakte: eigene DAV-Konten (CalDAV/CardDAV),
  // unabhängig von den Mailkonten. Master-Detail wie bei den Mailkonten.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { listDate } from "./format";
  import Icon from "./Icon.svelte";

  let accounts = $state<api.DavAccount[]>([]);
  let collections = $state<api.DavCollection[]>([]);
  let selectedId = $state<string | null>(null);
  let showForm = $state(false);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let confirmDelete = $state<string | null>(null);

  let form = $state({ name: "", url: "", username: "" });
  let notify = $state<api.NotifyPrefs | null>(null);

  async function setDefaultAlarm(v: string) {
    if (!notify) return;
    error = "";
    try {
      notify = await api.notifyPreferencesSet({ ...notify, defaultAlarm: v === "" ? null : Number(v) });
    } catch (e) {
      error = api.errorText(e);
    }
  }
  let password = $state("");

  // Etappe 10: Kalender und Adressbuch nur auf diesem Gerät; Kalender für
  // angenommene Einladungen je Mailkonto.
  let localOn = $state(false);
  let mailAccounts = $state<api.Account[]>([]);
  let inviteCal = $state<Record<string, number | null>>({});
  const calendarsAll = $derived(collections.filter((c) => c.kind === "calendar"));

  async function setLocal(on: boolean) {
    error = "";
    try {
      await api.davLocalSet(on);
      localOn = on;
      await load();
      await loadInvites();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function loadInvites() {
    try {
      mailAccounts = await api.listAccounts();
      const pairs = await Promise.all(mailAccounts.map(async (a) => [a.id, await api.inviteCalendarGet(a.id)] as const));
      inviteCal = Object.fromEntries(pairs);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function setInvite(accountId: string, v: string) {
    error = "";
    try {
      const id = v === "" ? null : Number(v);
      await api.inviteCalendarSet(accountId, id);
      inviteCal = { ...inviteCal, [accountId]: id };
    } catch (e) {
      error = api.errorText(e);
    }
  }

  const current = $derived(accounts.find((a) => a.id === selectedId) ?? accounts[0]);
  const mine = $derived(current ? collections.filter((c) => c.accountId === current.id) : []);

  async function load() {
    try {
      [accounts, collections] = await Promise.all([api.davListAccounts(), api.davListCollections()]);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  function closeForm() {
    showForm = false;
    form = { name: "", url: "", username: "" };
    password = "";
  }

  async function save() {
    busy = true;
    error = "";
    info = "";
    try {
      const r = await api.davAddAccount(form.name, form.url, form.username, password);
      info = `Konto angelegt: ${r.collections} ${r.collections === 1 ? "Sammlung" : "Sammlungen"} gefunden. Der erste Abgleich läuft.`;
      if (!r.credentialsPersistent) info += " Kein Schlüsselbund verfügbar: Das Passwort gilt nur bis zur nächsten Sperre.";
      selectedId = r.account.id;
      closeForm();
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
      password = "";
    }
  }

  async function sync(a: api.DavAccount) {
    busy = true;
    error = "";
    info = "";
    try {
      const r = await api.davSync(a.id);
      info = `Abgeglichen: ${r.changed} vom Server übernommen, ${r.removed} entfernt, ${r.sent} eigene Änderungen gesendet.`;
      if (r.conflicts > 0) info += ` ${r.conflicts} Konflikt(e): Beide Fassungen werden beim Eintrag angezeigt.`;
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function setTakt(a: api.DavAccount, minutes: number) {
    error = "";
    try {
      await api.davSetSyncInterval(a.id, minutes);
      accounts = accounts.map((x) => (x.id === a.id ? { ...x, syncMinutes: minutes } : x));
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function remove(a: api.DavAccount) {
    busy = true;
    error = "";
    try {
      await api.davDeleteAccount(a.id);
      confirmDelete = null;
      selectedId = null;
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void load();
    void loadInvites();
    api.davLocalGet().then(
      (v) => (localOn = v),
      () => {},
    );
    api.notifyPreferencesGet().then(
      (p) => (notify = p),
      () => {},
    );
  });
</script>

<div class="alarm local">
  <label class="check">
    <input type="checkbox" checked={localOn} onchange={(e) => setLocal(e.currentTarget.checked)} data-testid="lokal-schalter" />
    Kalender und Adressbuch nur auf diesem Gerät
  </label>
  <p class="hint">
    Ohne Server, verschlüsselt im Tresor. Ausschalten blendet sie aus; Termine und Kontakte bleiben erhalten
    und erscheinen beim Einschalten wieder.
  </p>
</div>

{#if mailAccounts.length > 0}
  <div class="alarm invites">
    <span class="lbl" id="einladungen-titel">Angenommene Einladungen speichern in</span>
    <ul aria-labelledby="einladungen-titel">
      {#each mailAccounts as m (m.id)}
        <li>
          <label for={`einladung-${m.id}`}>{m.name} ({m.email})</label>
          <select
            id={`einladung-${m.id}`}
            value={inviteCal[m.id] ?? ""}
            onchange={(e) => setInvite(m.id, e.currentTarget.value)}
            data-testid="einladung-kalender"
          >
            <option value="">jedes Mal fragen</option>
            {#each calendarsAll as c (c.id)}
              <option value={c.id}>{c.name}</option>
            {/each}
          </select>
        </li>
      {/each}
    </ul>
  </div>
{/if}

{#if notify}
  <div class="alarm">
    <label for="std-erinnerung">Standard-Erinnerung für Termine ohne eigene Erinnerung</label>
    <select id="std-erinnerung" value={notify.defaultAlarm ?? ""} onchange={(e) => setDefaultAlarm(e.currentTarget.value)} data-testid="std-erinnerung">
      <option value="">keine</option>
      <option value="15">15 Minuten vorher</option>
      <option value="60">1 Stunde vorher</option>
    </select>
  </div>
{/if}

<div class="md">
  <div class="md-list">
    <h2 class="sr-only">Kalender- und Kontaktkonten</h2>
    <ul class="accounts" aria-label="Kalender- und Kontaktkonten">
      {#each accounts as a (a.id)}
        <li>
          <button
            type="button"
            class="acc"
            class:sel={current?.id === a.id && !showForm}
            aria-current={current?.id === a.id ? "true" : undefined}
            onclick={() => { if (!showForm) { selectedId = a.id; confirmDelete = null; } }}
          >
            <span class="av" aria-hidden="true"><Icon name="calendar" size="s" /></span>
            <span class="txt"><b>{a.name}</b><small>{a.username}</small></span>
          </button>
        </li>
      {/each}
    </ul>
    {#if accounts.length === 0 && !showForm}
      <p class="hint pad">Noch kein Kalender- oder Kontaktkonto.</p>
    {/if}
    <div class="md-foot">
      <button type="button" class="iconbtn" onclick={() => { closeForm(); showForm = true; }} disabled={busy || showForm} aria-label="Konto hinzufügen" title="Konto hinzufügen" data-testid="dav-neu">
        <Icon name="plus" />
      </button>
    </div>
  </div>

  <div class="md-detail">
    {#if !showForm && current}
      {@const a = current}
      <div class="detail">
        <h3>{a.name}</h3>
        <dl>
          <dt>Server</dt><dd>{a.url}</dd>
          <dt>Benutzername</dt><dd>{a.username}</dd>
          <dt>Passwort</dt><dd>im Schlüsselbund des Systems</dd>
          <dt>Letzter Abgleich</dt><dd>{a.lastSync ? listDate(a.lastSync) : "noch nicht"}</dd>
          <dt><label for="dav-takt">Automatisch abgleichen</label></dt>
          <dd>
            <select id="dav-takt" value={a.syncMinutes} onchange={(e) => setTakt(a, Number((e.currentTarget as HTMLSelectElement).value))} data-testid="dav-takt">
              {#each api.SYNC_MINUTES as m (m)}
                <option value={m}>{m === 1 ? "jede Minute" : `alle ${m} Minuten`}</option>
              {/each}
            </select>
          </dd>
          <dt>Sammlungen</dt>
          <dd>
            {#if mine.length === 0}–{/if}
            <ul class="colls">
              {#each mine as c (c.id)}
                <li>
                  {#if c.kind === "calendar"}
                    <span class="swatch" style:--cal-color={c.color ?? "var(--accent)"} aria-hidden="true"></span>
                  {:else}
                    <Icon name="contacts" size="s" />
                  {/if}
                  {c.name} <small>({c.kind === "calendar" ? "Kalender" : "Adressbuch"}, {c.count})</small>
                </li>
              {/each}
            </ul>
          </dd>
        </dl>
        <div class="actions">
          <button type="button" class="secondary" onclick={() => sync(a)} disabled={busy}>Jetzt abgleichen</button>
          {#if confirmDelete === a.id}
            <button type="button" class="danger" onclick={() => remove(a)} disabled={busy} data-testid="dav-loeschen-bestaetigen">Konto und lokale Daten löschen</button>
            <button type="button" class="secondary" onclick={() => (confirmDelete = null)}>Abbrechen</button>
          {:else}
            <button type="button" class="danger" onclick={() => (confirmDelete = a.id)} disabled={busy}>Löschen …</button>
          {/if}
        </div>
        {#if confirmDelete === a.id}
          <p class="warning">
            Gelöscht werden auf diesem Gerät alle Termine und Kontakte dieses Kontos sowie das gespeicherte
            Passwort. Auf dem Server bleiben sie erhalten.
          </p>
        {/if}
      </div>
    {/if}

    {#if showForm}
      <form onsubmit={(e) => { e.preventDefault(); void save(); }}>
        <h3>Neues Kalender- und Kontaktkonto</h3>
        <label>Name des Kontos <input bind:value={form.name} required maxlength="100" data-testid="dav-name" /></label>
        <label>Server-Adresse
          <input bind:value={form.url} required placeholder="https://dav.example.org" data-testid="dav-url" />
        </label>
        <label>Benutzername <input bind:value={form.username} required autocomplete="username" data-testid="dav-benutzer" /></label>
        <label>Passwort <input type="password" bind:value={password} required autocomplete="current-password" data-testid="dav-passwort" /></label>
        <p class="hint">
          Nur verschlüsselte Verbindungen (https). Die App sucht Kalender und Adressbücher selbst
          (CalDAV/CardDAV). Leitet der Server auf eine andere Adresse um, wird abgebrochen; das Passwort
          geht nie an einen anderen Server. Viele Anbieter verlangen ein App-Passwort.
        </p>
        <div class="actions">
          <button type="submit" disabled={busy}>{busy ? "Verbindung wird geprüft …" : "Prüfen und speichern"}</button>
          <button type="button" class="secondary" onclick={closeForm} disabled={busy}>Abbrechen</button>
        </div>
      </form>
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if info}<p class="info" role="status">{info}</p>{/if}
  </div>
</div>

<style>
  .alarm {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-5);
    border-bottom: 1px solid var(--line);
  }
  .alarm label {
    margin: 0;
    color: var(--text);
    font-weight: 400;
  }
  .alarm select {
    width: auto;
  }
  .alarm.local,
  .alarm.invites {
    display: grid;
    gap: var(--sp-1);
  }
  .alarm .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .alarm .hint {
    margin: 0;
  }
  .invites .lbl {
    color: var(--text);
  }
  .invites ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--sp-1);
  }
  .invites li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .md {
    display: grid;
    grid-template-columns: 220px 1fr;
    min-height: 460px;
    /* Füllt die Resthöhe des Einstellungsdialogs (Liste bis unten grau). */
    flex: 1 0 auto;
  }
  .md-list {
    border-right: 1px solid var(--line);
    background: var(--bg-sidebar);
    display: flex;
    flex-direction: column;
  }
  ul.accounts {
    list-style: none;
    margin: 0;
    padding: var(--sp-2);
    flex: 1;
    display: grid;
    align-content: start;
    gap: 2px;
  }
  .acc {
    all: unset;
    box-sizing: border-box;
    width: 100%;
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    padding: 6px var(--sp-2);
    border-radius: var(--radius-s);
    cursor: pointer;
    color: var(--text);
  }
  .acc:hover {
    background: var(--bg-hover);
  }
  .acc:focus-visible {
    outline: 2px solid var(--focus);
  }
  .acc.sel {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .acc.sel small {
    color: inherit;
    opacity: 0.85;
  }
  .av {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    flex: none;
    background: var(--accent);
    color: var(--on-accent);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .acc.sel .av {
    background: var(--on-accent);
    color: var(--sel-bg);
  }
  .txt {
    display: grid;
    min-width: 0;
  }
  .txt b {
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .txt small {
    font-size: var(--fs-xs);
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .md-foot {
    border-top: 1px solid var(--line);
    padding: 4px;
  }
  .pad {
    padding: 0 var(--sp-3);
  }
  .md-detail {
    padding: var(--sp-4) var(--sp-5) var(--sp-5);
    display: grid;
    gap: var(--sp-3);
    align-content: start;
    min-width: 0;
  }
  .detail,
  form {
    display: grid;
    gap: var(--sp-3);
  }
  dl {
    display: grid;
    grid-template-columns: 150px 1fr;
    gap: var(--sp-2) var(--sp-3);
    margin: 0;
  }
  dt {
    color: var(--text-2);
    font-size: var(--fs-s);
    text-align: right;
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .colls {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  .colls li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .colls small {
    color: var(--text-2);
  }
  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--cal-color);
    flex: none;
  }
  h3 {
    margin: 0;
    font-size: var(--fs-l);
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
</style>
