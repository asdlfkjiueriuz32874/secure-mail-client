<script lang="ts">
  // Einstellungen → Kalender & Kontakte: eigene DAV-Konten (CalDAV/CardDAV),
  // unabhängig von den Mailkonten. Master-Detail wie bei den Mailkonten.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { listDate } from "./format";
  import Icon from "./Icon.svelte";
  import ColorPicker from "./ColorPicker.svelte";
  import { collectionColor } from "./davcolors";

  let accounts = $state<api.DavAccount[]>([]);
  let collections = $state<api.DavCollection[]>([]);
  let selectedId = $state<string | null>(null);
  let showForm = $state(false);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let confirmDelete = $state<string | null>(null);

  let form = $state({ name: "", url: "", username: "" });
  // Abonnierter Kalender (iCal-Adresse, nur lesbar).
  let showSub = $state(false);
  let sub = $state({ name: "", url: "", minutes: 60 });

  function closeSub() {
    showSub = false;
    sub = { name: "", url: "", minutes: 60 };
  }

  async function subscribe() {
    busy = true;
    error = "";
    info = "";
    try {
      const r = await api.davSubscribe(sub.name, sub.url, sub.minutes);
      info = `Kalender abonniert: ${r.events} ${r.events === 1 ? "Termin" : "Termine"} übernommen.`;
      if (r.skipped > 0) info += ` ${r.skipped} unlesbare Termine übersprungen.`;
      selectedId = r.account.id;
      closeSub();
      await load();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  /** Nur der Servername; der Pfad kann ein Geheimnis enthalten. */
  function hostOf(url: string): string {
    try {
      return new URL(url).host;
    } catch {
      return "–";
    }
  }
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
  const calendarsAll = $derived(collections.filter((c) => c.kind === "calendar" && !c.readonly));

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

  // Feature 29: Farbe je Kalender/Adressbuch, nur auf diesem Gerät.
  const localColls = $derived(collections.filter((c) => c.local));
  async function setColor(c: api.DavCollection, key: string | null) {
    error = "";
    try {
      await api.davSetCollectionColor(c.id, key);
      collections = collections.map((x) => (x.id === c.id ? { ...x, colorKey: key } : x));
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
      if (a.subscription) {
        info = `Aktualisiert: ${r.changed} ${r.changed === 1 ? "Termin" : "Termine"}, ${r.removed} entfernt.`;
        await load();
        return;
      }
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

  // Vom Relay eingerichtete DAV-Konten: schreibgeschützt.
  let managed = $state<string[]>([]);

  onMount(() => {
    void load();
    api.relayManaged().then(
      (m) => (managed = m.dav),
      () => {},
    );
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
  {#if localOn && localColls.length > 0}
    <ul class="colls" data-testid="lokal-farben">
      {#each localColls as c (c.id)}
        <li>
          <span class="cname">{c.name} <small>({c.kind === "calendar" ? "Kalender" : "Adressbuch"})</small></span>
          <ColorPicker collection={c} onchange={(k) => setColor(c, k)} />
        </li>
      {/each}
    </ul>
  {/if}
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
            class:sel={current?.id === a.id && !showForm && !showSub}
            aria-current={current?.id === a.id ? "true" : undefined}
            onclick={() => { if (!showForm && !showSub) { selectedId = a.id; confirmDelete = null; } }}
          >
            <span class="av" aria-hidden="true"><Icon name={a.subscription ? "globe" : "calendar"} size="s" /></span>
            <span class="txt"><b>{a.name}</b><small>{a.subscription ? "Abonnierter Kalender" : a.username}</small></span>
          </button>
        </li>
      {/each}
    </ul>
    {#if accounts.length === 0 && !showForm && !showSub}
      <p class="hint pad">Noch kein Kalender- oder Kontaktkonto.</p>
    {/if}
    <div class="md-foot">
      <button type="button" class="iconbtn" onclick={() => { closeSub(); closeForm(); showForm = true; }} disabled={busy || showForm} aria-label="Konto hinzufügen" title="Konto hinzufügen" data-testid="dav-neu">
        <Icon name="plus" />
      </button>
      <button type="button" class="iconbtn" onclick={() => { closeForm(); closeSub(); showSub = true; }} disabled={busy || showSub} aria-label="Kalender abonnieren" title="Kalender abonnieren (iCal-Adresse)" data-testid="abo-neu">
        <Icon name="globe" />
      </button>
    </div>
  </div>

  <div class="md-detail">
    {#if !showForm && !showSub && current?.subscription}
      {@const a = current}
      <div class="detail">
        <h3>{a.name}</h3>
        <dl>
          <dt>Art</dt><dd>Abonnierter Kalender (nur lesbar)</dd>
          <dt>Server</dt><dd>{hostOf(a.url)}</dd>
          <dt>Letzte Aktualisierung</dt><dd>{a.lastSync ? listDate(a.lastSync) : "noch nicht"}</dd>
          <dt><label for="abo-takt">Automatisch aktualisieren</label></dt>
          <dd>
            <select id="abo-takt" value={a.syncMinutes} onchange={(e) => setTakt(a, Number((e.currentTarget as HTMLSelectElement).value))} data-testid="abo-takt">
              {#each api.REFRESH_MINUTES as m (m)}
                <option value={m}>{api.intervalLabel(m)}</option>
              {/each}
            </select>
          </dd>
          <dt>Termine</dt><dd>{mine[0]?.count ?? 0}</dd>
          {#if mine[0]}
            <dt>Farbe</dt>
            <dd><ColorPicker collection={mine[0]} onchange={(k) => setColor(mine[0]!, k)} /></dd>
          {/if}
        </dl>
        <p class="hint">
          Termine kommen nur aus der abonnierten Datei. Sie lassen sich ansehen, aber nicht ändern; jede
          Aktualisierung ersetzt sie vollständig.
        </p>
        <div class="actions">
          <button type="button" class="secondary" onclick={() => sync(a)} disabled={busy} data-testid="abo-aktualisieren">Jetzt aktualisieren</button>
          {#if confirmDelete === a.id}
            <button type="button" class="danger" onclick={() => remove(a)} disabled={busy} data-testid="dav-loeschen-bestaetigen">Abo und Termine löschen</button>
            <button type="button" class="secondary" onclick={() => (confirmDelete = null)}>Abbrechen</button>
          {:else}
            <button type="button" class="danger" onclick={() => (confirmDelete = a.id)} disabled={busy}>Abo löschen …</button>
          {/if}
        </div>
      </div>
    {:else if !showForm && !showSub && current}
      {@const a = current}
      <div class="detail">
        <h3>{a.name}</h3>
        {#if managed.includes(a.id)}
          <p class="managed" data-testid="vom-relay">
            <Icon name="lock" size="s" /> Vom Relay eingerichtet. Server, Zugangsdaten und Löschen verwaltet der Relay-Betreiber.
          </p>
        {/if}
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
                  <span class="cname">
                    {#if c.kind === "calendar"}
                      <span class="swatch" style:--cal-color={collectionColor(c)} aria-hidden="true" data-testid="sammlung-farbe"></span>
                    {:else}
                      <span class="book" style:--cal-color={collectionColor(c)} aria-hidden="true" data-testid="sammlung-farbe"><Icon name="contacts" size="s" /></span>
                    {/if}
                    {c.name} <small>({c.kind === "calendar" ? "Kalender" : "Adressbuch"}, {c.count})</small>
                  </span>
                  <ColorPicker collection={c} onchange={(k) => setColor(c, k)} />
                </li>
              {/each}
            </ul>
          </dd>
        </dl>
        <div class="actions">
          <button type="button" class="secondary" onclick={() => sync(a)} disabled={busy}>Jetzt abgleichen</button>
          {#if managed.includes(a.id)}
            <!-- vom Relay eingerichtet: kein Löschen -->
          {:else if confirmDelete === a.id}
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

    {#if showSub}
      <form onsubmit={(e) => { e.preventDefault(); void subscribe(); }}>
        <h3>Kalender abonnieren</h3>
        <label>Name <input bind:value={sub.name} required maxlength="100" data-testid="abo-name" /></label>
        <label>Adresse (iCal)
          <input
            bind:value={sub.url}
            required
            placeholder="https://kalender.example.org/intern.ics oder webcal://…"
            autocomplete="off"
            spellcheck="false"
            data-testid="abo-url"
          />
        </label>
        <label>Automatisch aktualisieren
          <select bind:value={sub.minutes} data-testid="abo-takt-neu">
            {#each api.REFRESH_MINUTES as m (m)}
              <option value={m}>{api.intervalLabel(m)}</option>
            {/each}
          </select>
        </label>
        <p class="hint">
          Nur verschlüsselte Adressen (https:// oder webcal://). Der Kalender ist nur lesbar; Termine
          lassen sich ansehen, aber nicht ändern. Die Adresse kann ein Geheimnis enthalten und wird nur
          verschlüsselt im Tresor gespeichert. Ist ein Relay eingestellt, läuft der Abruf darüber.
        </p>
        <div class="actions">
          <button type="submit" disabled={busy}>{busy ? "Kalender wird geladen …" : "Laden und abonnieren"}</button>
          <button type="button" class="secondary" onclick={closeSub} disabled={busy}>Abbrechen</button>
        </div>
      </form>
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
  /* Einstellungen über der Kontenliste: Beschriftung oben, Auswahlliste
   * darunter in eigener Zeile, einheitlich breit (Feature 20). */
  .alarm {
    display: grid;
    gap: var(--sp-1);
    padding: var(--sp-3) var(--sp-5);
    border-bottom: 1px solid var(--line);
  }
  .alarm label {
    margin: 0;
    color: var(--text);
    font-weight: 400;
  }
  .alarm select {
    width: 100%;
    max-width: var(--field-w);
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
    gap: var(--sp-2);
  }
  .invites li {
    display: grid;
    gap: var(--sp-1);
  }
  .invites li label {
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .managed {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .md {
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: minmax(0, 1fr);
    /* Füllt genau die Resthöhe des Einstellungsdialogs; Liste und Detail
     * scrollen innen, die Knopfleiste unter der Liste bleibt sichtbar
     * (Issue #93). Nur bei sehr kleinem Fenster scrollt der ganze Reiter. */
    flex: 1 1 0;
    min-height: 260px;
  }
  .md-list {
    border-right: 1px solid var(--line);
    background: var(--bg-sidebar);
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  ul.accounts {
    list-style: none;
    margin: 0;
    padding: var(--sp-2);
    flex: 1;
    min-height: 0;
    overflow-y: auto;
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
    flex: none;
    border-top: 1px solid var(--line);
    padding: 4px;
  }
  .pad {
    padding: 0 var(--sp-3);
  }
  .md-detail {
    min-height: 0;
    overflow-y: auto;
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
    gap: var(--sp-2);
  }
  .colls li {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--sp-1) var(--sp-3);
  }
  .cname {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .book {
    display: inline-flex;
    color: var(--cal-color);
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
