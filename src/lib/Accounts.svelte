<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import Icon from "./Icon.svelte";
  import PalettePicker from "./PalettePicker.svelte";
  import AccountAliases from "./AccountAliases.svelte";
  import { COLOR_LABELS, accountColorKey } from "./davcolors";

  let accounts = $state<api.Account[]>([]);
  // Gewähltes Konto in der Liste (Master-Detail).
  let selectedId = $state<string | null>(null);
  // Signatur je Konto (im Tresor).
  let sigs = $state<Record<string, string>>({});
  let sigDraft = $state<{ id: string; text: string } | null>(null);
  $effect(() => {
    const id = current?.id;
    if (!id || sigs[id] !== undefined) return;
    api.accountSignatureGet(id).then(
      (t) => (sigs = { ...sigs, [id]: t }),
      () => {},
    );
  });
  async function saveSig(a: { id: string }) {
    if (!sigDraft || sigDraft.id !== a.id) return;
    error = "";
    try {
      await api.accountSignatureSet(a.id, sigDraft.text);
      sigs = { ...sigs, [a.id]: sigDraft.text.trim() };
      sigDraft = null;
      info = "Signatur gespeichert.";
    } catch (e) {
      error = api.errorText(e);
    }
  }

  // Kontofarbe (Feature 39): nur auf diesem Gerät; ohne Wahl automatisch.
  let colorKeys = $state<Record<string, string>>({});
  void Promise.resolve()
    .then(() => api.accountColorsGet())
    .then((m) => (colorKeys = m ?? {}))
    .catch(() => {});
  async function setColor(a: { id: string }, key: string | null) {
    error = "";
    try {
      colorKeys = await api.accountColorSet(a.id, key);
      info = "Farbe gespeichert.";
    } catch (e) {
      error = api.errorText(e);
    }
  }

  // Umfang des Mail-Abgleichs (Feature 35): beim Anlegen und je Konto.
  let scopeAll = $state(false);
  let scopeMonths = $state(12);
  let since = $state<Record<string, number | null>>({});
  $effect(() => {
    const id = current?.id;
    if (!id || since[id] !== undefined) return;
    api.accountSyncSinceGet(id).then(
      (v) => (since = { ...since, [id]: v }),
      () => {},
    );
  });
  const sinceDate = (t: number) =>
    new Date(t * 1000).toLocaleDateString("de-DE", { day: "numeric", month: "long", year: "numeric" });
  async function setScope(a: { id: string }, v: string) {
    if (v === "keep") return;
    error = "";
    try {
      const t = await api.accountSyncSinceSet(a.id, v === "all" ? null : Number(v));
      since = { ...since, [a.id]: t };
      info =
        t === null
          ? "Alle Nachrichten werden abgeglichen; ältere werden beim nächsten Abgleich nachgeladen."
          : `Neue Nachrichten ab ${sinceDate(t)}; ältere werden nicht nachgeladen.`;
    } catch (e) {
      error = api.errorText(e);
    }
  }

  // Betreff verschlüsselter Nachrichten außen verbergen (je Konto).
  let hideSubject = $state<Record<string, boolean>>({});
  $effect(() => {
    const id = current?.id;
    if (!id || hideSubject[id] !== undefined) return;
    api.accountProtectSubjectGet(id).then(
      (v) => (hideSubject = { ...hideSubject, [id]: v }),
      () => {},
    );
  });
  async function setHideSubject(a: { id: string }, box: HTMLInputElement) {
    const on = box.checked;
    error = "";
    try {
      await api.accountProtectSubjectSet(a.id, on);
      hideSubject = { ...hideSubject, [a.id]: on };
      info = on ? "Betreff wird bei Verschlüsselung verborgen." : "Betreff bleibt bei Verschlüsselung sichtbar.";
    } catch (e) {
      box.checked = !on; // gespeicherten Stand wieder anzeigen
      error = api.errorText(e);
    }
  }

  const current = $derived(accounts.find((a) => a.id === selectedId) ?? accounts[0] ?? null);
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

  // Abgleich-Takt je Konto.
  let takt = $state<Record<string, number>>({});
  let confirmForget = $state<string | null>(null);

  // Vom Relay eingerichtete Konten: schreibgeschützt.
  let managed = $state<string[]>([]);

  async function load() {
    try {
      accounts = await api.listAccounts();
    } catch (e) {
      error = api.errorText(e);
    }
    try {
      managed = (await api.relayManaged()).accounts;
    } catch {
      managed = [];
    }
    try {
      const info = await api.mailSyncInfo();
      takt = Object.fromEntries(info.map((i) => [i.accountId, i.syncMinutes]));
    } catch {
      // Anzeige ist nicht wesentlich
    }
  }

  async function setTakt(a: api.Account, minutes: number) {
    error = "";
    try {
      await api.setMailSyncInterval(a.id, minutes);
      takt = { ...takt, [a.id]: minutes };
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function forget(a: api.Account) {
    if (confirmForget !== a.id) {
      confirmForget = a.id;
      return;
    }
    error = "";
    info = "";
    try {
      await api.forgetAccountPassword(a.id);
      info = "Das gespeicherte Passwort wurde entfernt. Beim nächsten Abgleich fragt die App danach.";
    } catch (e) {
      error = api.errorText(e);
    } finally {
      confirmForget = null;
    }
  }

  // Reihenfolge wie bei den Regeln (#150); Seitenleiste und gemeinsamer
  // Posteingang folgen über das Fensterereignis.
  async function move(id: string, up: boolean) {
    await run(async () => {
      // Die automatische Kontofarbe hängt an der Stelle in der Liste: vor
      // dem Umsortieren als feste Farbe übernehmen, damit sie bleibt.
      for (const [i, a] of accounts.entries()) {
        if (!colorKeys[a.id]) colorKeys = await api.accountColorSet(a.id, accountColorKey(i, null));
      }
      await api.reorderAccount(id, up);
      await load();
      window.dispatchEvent(new Event(api.ACCOUNTS_CHANGED));
      info = "Reihenfolge geändert.";
    });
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
    scopeAll = false;
    scopeMonths = 12;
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
        const months = scopeAll ? null : Math.round(scopeMonths);
        if (months !== null && (!Number.isFinite(months) || months < 1 || months > 120)) {
          throw "Zeitraum: 1 bis 120 Monate.";
        }
        const r = await api.addAccount($state.snapshot(form), password, months);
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

<div class="md">
  <div class="md-list">
    <h2 class="sr-only">Konten</h2>
    <ul class="accounts" aria-label="Konten">
      {#each accounts as a, i (a.id)}
        <li>
          <button
            type="button"
            class="acc"
            class:sel={current?.id === a.id && !(showForm && !editing)}
            aria-current={current?.id === a.id ? "true" : undefined}
            onclick={() => { if (!showForm) { selectedId = a.id; confirmDelete = null; summary = null; } }}
          >
            <span class="av" aria-hidden="true">{a.name.slice(0, 1).toUpperCase()}</span>
            <span class="txt"><b>{a.name}</b><small>{a.email}</small></span>
          </button>
          {#if accounts.length > 1}
            <span class="order">
              <button type="button" class="iconbtn" aria-label={`${a.name} nach oben`} disabled={busy || i === 0} onclick={() => move(a.id, true)} data-testid="konto-hoch">
                <Icon name="chevronUp" size="s" />
              </button>
              <button type="button" class="iconbtn" aria-label={`${a.name} nach unten`} disabled={busy || i === accounts.length - 1} onclick={() => move(a.id, false)} data-testid="konto-runter">
                <Icon name="chevronDown" size="s" />
              </button>
            </span>
          {/if}
        </li>
      {/each}
    </ul>
    {#if accounts.length === 0 && !showForm}
      <p class="hint pad">Noch kein Konto eingerichtet.</p>
    {/if}
    <div class="md-foot">
      <button type="button" class="iconbtn" onclick={() => { closeForm(); showForm = true; }} disabled={busy || showForm} aria-label="Konto hinzufügen" title="Konto hinzufügen">
        <Icon name="plus" />
      </button>
    </div>
  </div>

  <div class="md-detail">
  {#if !showForm && current}
    {@const a = current}
    <div class="detail">
      <h3>{a.name}</h3>
      {#if managed.includes(a.id)}
        <p class="managed" data-testid="vom-relay">
          <Icon name="lock" size="s" /> Vom Relay eingerichtet. Server, Zugangsdaten und Löschen verwaltet der Relay-Betreiber.
        </p>
      {/if}
      <dl>
        <dt>E-Mail-Adresse</dt><dd>{a.email}</dd>
        <dt>Benutzername</dt><dd>{a.username}</dd>
        <dt>Posteingang (IMAP)</dt><dd>{a.imapHost}:{a.imapPort} · {a.imapSecurity === "tls" ? "SSL/TLS" : "STARTTLS"}</dd>
        <dt>Postausgang (SMTP)</dt><dd>{a.smtpHost}:{a.smtpPort} · {a.smtpSecurity === "tls" ? "SSL/TLS" : "STARTTLS"}</dd>
        <dt>Passwort</dt>
        <dd class="pw">
          im Schlüsselbund des Systems
          {#if !managed.includes(a.id)}
            <button type="button" class="link" onclick={() => forget(a)} data-testid="passwort-entfernen">
              {confirmForget === a.id ? "Wirklich entfernen?" : "Gespeichertes Passwort entfernen"}
            </button>
          {/if}
        </dd>
      </dl>
      <div class="opts">
        <label for={`takt-${a.id}`}>Automatisch abgleichen</label>
        <select id={`takt-${a.id}`} value={takt[a.id] ?? 1} onchange={(e) => setTakt(a, Number(e.currentTarget.value))} data-testid="mail-takt">
          {#each [1, 5, 10, 30, 60] as m (m)}
            <option value={m}>{m === 1 ? "jede Minute" : `alle ${m} Minuten`}</option>
          {/each}
        </select>
        <label for={`umfang-${a.id}`}>Umfang</label>
        <select id={`umfang-${a.id}`} value={since[a.id] ? "keep" : "all"} onchange={(e) => setScope(a, e.currentTarget.value)} data-testid="abgleich-umfang">
          {#if since[a.id]}<option value="keep">Nachrichten ab {sinceDate(since[a.id]!)}</option>{/if}
          <option value="all">Alle Nachrichten</option>
          {#each api.SYNC_MONTH_CHOICES as m (m)}<option value={String(m)}>Letzte {m === 1 ? "1 Monat" : `${m} Monate`} (ab heute)</option>{/each}
        </select>
        <label class="check" for={`betreff-${a.id}`}>
          <input
            type="checkbox"
            id={`betreff-${a.id}`}
            checked={hideSubject[a.id] ?? false}
            onchange={(e) => setHideSubject(a, e.currentTarget)}
            aria-describedby={`betreff-hinweis-${a.id}`}
            data-testid="betreff-verbergen"
          />
          Betreff verschlüsseln
        </label>
        <small class="hint" id={`betreff-hinweis-${a.id}`}>
          Bei verschlüsselten Nachrichten steht außen dann nur „[...]“. Aus: Der Betreff ist für
          Mailserver und Empfänger vor dem Entschlüsseln lesbar, der Inhalt bleibt verschlüsselt.
        </small>
        <span id={`farbe-${a.id}`}>Farbe</span>
        <div class="farbe">
          <PalettePicker label={`Farbe für ${a.name}`} group={`konto-${a.id}`} value={colorKeys[a.id]} onchange={(k) => setColor(a, k)} />
          <small class="hint" data-testid="kontofarbe-hinweis">
            {colorKeys[a.id] ? "" : `Automatisch: ${COLOR_LABELS[accountColorKey(accounts.findIndex((x) => x.id === a.id), null)]}. `}Kennzeichnet das Konto im gemeinsamen Posteingang.
          </small>
        </div>
        <label for={`sig-${a.id}`}>Signatur</label>
        <div class="sig">
          {#key a.id}
            <textarea
              id={`sig-${a.id}`}
              rows="4"
              maxlength="4000"
              value={sigs[a.id] ?? ""}
              oninput={(e) => (sigDraft = { id: a.id, text: e.currentTarget.value })}
              data-testid="signatur"
            ></textarea>
          {/key}
          <div class="sigrow">
            <button type="button" class="small secondary" onclick={() => saveSig(a)} disabled={sigDraft?.id !== a.id} data-testid="signatur-speichern">Signatur speichern</button>
            <small class="hint">Wird neuen Nachrichten, Antworten und Weiterleitungen angefügt (mit „-- “ davor).</small>
          </div>
        </div>
        <span id={`aliase-${a.id}`}>Aliase</span>
        <div role="group" aria-labelledby={`aliase-${a.id}`}>
          {#key a.id}
            <AccountAliases accountId={a.id} accountName={a.name} readonly={managed.includes(a.id)} />
          {/key}
        </div>
      </div>
      <div class="actions">
        <button type="button" class="secondary" onclick={() => test(a)} disabled={busy}>Testen</button>
        {#if !managed.includes(a.id)}
          <button type="button" class="secondary" onclick={() => startEdit(a)} disabled={busy || showForm}>Bearbeiten</button>
          {#if confirmDelete === a.id}
            <button type="button" class="danger" onclick={() => remove(a)} disabled={busy}>Konto und lokale Daten löschen</button>
            <button type="button" class="secondary" onclick={() => { confirmDelete = null; summary = null; }}>Abbrechen</button>
          {:else}
            <button type="button" class="danger" onclick={() => askDelete(a)} disabled={busy}>Löschen …</button>
          {/if}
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
    </div>
  {/if}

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

      {#if !editing}
        <fieldset data-testid="umfang-neu">
          <legend>Umfang des Abgleichs</legend>
          <label class="check"><input type="radio" name="umfang" checked={!scopeAll} onchange={() => (scopeAll = false)} data-testid="umfang-monate" /> Nachrichten der letzten
            <input class="months" type="number" min="1" max="120" bind:value={scopeMonths} disabled={scopeAll} aria-label="Anzahl Monate" data-testid="umfang-anzahl" /> Monate</label>
          <label class="check"><input type="radio" name="umfang" checked={scopeAll} onchange={() => (scopeAll = true)} data-testid="umfang-alle" /> Alle Nachrichten</label>
          <p class="hint">Ältere Nachrichten bleiben auf dem Server und werden nicht geladen. Änderbar in den Kontoeinstellungen.</p>
        </fieldset>
      {/if}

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
  </div>
</div>

<style>
  .farbe {
    display: grid;
    gap: var(--sp-1);
  }
  input.months {
    width: 64px;
    margin: 0 var(--sp-1);
  }
  .md {
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: minmax(0, 1fr);
    /* Füllt genau die Resthöhe des Einstellungsdialogs; Liste und Detail
     * scrollen innen, „+“ unter der Liste bleibt sichtbar (Issue #93). */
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
  ul.accounts li {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  ul.accounts .acc {
    flex: 1;
    min-width: 0;
  }
  .order {
    display: flex;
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
    font-size: var(--fs-xs);
    font-weight: 600;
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
  .pw {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: baseline;
  }
  .detail {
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
  h3 {
    margin: 0;
    font-size: var(--fs-l);
  }
  .summary {
    font-size: var(--fs-s);
    padding: var(--sp-2) var(--sp-3);
    border-left: 3px solid var(--danger);
    background: var(--danger-bg);
    border-radius: 0 var(--radius-s) var(--radius-s) 0;
  }
  .summary p {
    margin: 0 0 0.2rem;
  }
  .summary ul {
    margin: 0;
    padding-left: 1.1rem;
  }
  .summary li.warn {
    color: var(--danger);
    font-weight: 600;
  }
  /* Einstellungen des Kontos: Beschriftung oben, Feld darunter (Feature 20). */
  .managed {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .opts {
    display: grid;
    gap: var(--sp-1);
    max-width: 520px;
  }
  .opts > label {
    margin-top: var(--sp-2);
  }
  .opts > label:first-child {
    margin-top: 0;
  }
  .opts > label.check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
  .opts > .hint {
    margin: 0;
  }
  .opts > select {
    width: 100%;
    max-width: var(--field-w);
  }
  .sig textarea {
    width: 100%;
    box-sizing: border-box;
    resize: vertical;
  }
  .sigrow {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
    margin-top: var(--sp-1);
  }
</style>
