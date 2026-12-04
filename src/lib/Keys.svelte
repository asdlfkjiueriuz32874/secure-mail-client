<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import {
    fingerprint,
    fullDate,
    importActionLabel,
    keySourceLabel,
    keyStatusLabel,
    publishStateLabel,
  } from "./format";

  let keys = $state<api.StoredKey[]>([]);
  let accounts = $state<api.Account[]>([]);
  let accountId = $state<string>("");
  let text = $state("");
  let showText = $state(false);
  let passphrase = $state("");
  let needsPassphrase = $state<"text" | "file" | null>(null);
  let results = $state<api.ImportResult[]>([]);
  let confirmDelete = $state<string | null>(null);
  let busy = $state(false);
  let error = $state("");

  async function load() {
    [keys, accounts] = await Promise.all([api.listKeys(), api.listAccounts()]);
  }

  async function run(f: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await f();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  function handle(o: api.ImportOutcome, source: "text" | "file") {
    if (o.cancelled) return;
    if (o.needsPassphrase) {
      needsPassphrase = source;
      return;
    }
    needsPassphrase = null;
    passphrase = "";
    results = o.results;
    if (source === "text") {
      text = "";
      showText = false;
    }
  }

  const importFile = () =>
    run(async () => {
      results = [];
      handle(await api.importKeysFile(accountId || null), "file");
      await load();
    });

  const importText = () =>
    run(async () => {
      results = [];
      handle(await api.importKeysText(text, needsPassphrase === "text" ? passphrase : null, accountId || null), "text");
      await load();
    });

  const submitPassphrase = () =>
    run(async () => {
      if (needsPassphrase === "file") handle(await api.importKeysPending(passphrase), "file");
      else await importText();
      passphrase = "";
      await load();
    });

  const cancelPassphrase = () =>
    run(async () => {
      await api.cancelKeyImport();
      needsPassphrase = null;
      passphrase = "";
    });

  const remove = (fpr: string) =>
    run(async () => {
      confirmDelete = null;
      await api.deleteKey(fpr);
      await load();
    });

  const accountName = (id: string | null) => accounts.find((a) => a.id === id)?.name ?? "";

  // Ansicht: eigene Schlüssel und Kontakte getrennt, mit Filter.
  let filter = $state("");
  const matches = (k: api.KeyInfo) => {
    const f = filter.trim().toLowerCase();
    return !f || k.userIds.some((u) => u.toLowerCase().includes(f)) || k.fingerprint.toLowerCase().includes(f.replace(/\s/g, ""));
  };
  const ownAll = $derived(keys.filter((k) => k.secret));
  const contactsAll = $derived(keys.filter((k) => !k.secret));
  const own = $derived(ownAll.filter(matches));
  const contacts = $derived(contactsAll.filter(matches));

  // Ansicht: alle, eigene, Kontakte oder Online-Suche.
  type View = "alle" | "eigene" | "kontakte" | "online";
  const VIEWS: { id: View; label: string }[] = [
    { id: "alle", label: "Alle" },
    { id: "eigene", label: "Eigene" },
    { id: "kontakte", label: "Kontakte" },
    { id: "online", label: "Online suchen" },
  ];
  let view = $state<View>("alle");

  // Online-Suche: nur auf Knopfdruck.
  let searchEmail = $state("");
  let found = $state<api.FoundKey[] | null>(null);
  const search = () =>
    run(async () => {
      found = null;
      found = await api.lookupKeys(searchEmail.trim());
    });
  const takeOver = (fpr: string) =>
    run(async () => {
      results = (await api.importFoundKey(fpr)).results;
      await load();
      if (found) found = found.map((f) => (f.fingerprint === fpr ? { ...f, stored: true } : f));
    });

  // Erzeugen (Etappe 19): nach Bestätigung, für ein gewähltes Konto.
  let genAccount = $state("");
  let confirmGenerate = $state(false);
  let info = $state("");
  const generate = () =>
    run(async () => {
      confirmGenerate = false;
      const k = await api.generateKey(genAccount);
      await load();
      info = `Neuer Schlüssel erzeugt: ${fingerprint(k.fingerprint)}`;
    });

  // Export: Datei wählt der Kern im Systemdialog. Privat nur mit Passphrase
  // (mindestens 12 Zeichen, zweimal eingegeben); sie wird nicht gespeichert.
  let exportSecretFor = $state<string | null>(null);
  let exportPw = $state("");
  let exportPw2 = $state("");
  const exportOk = $derived(exportPw.length >= 12 && exportPw === exportPw2);
  const exportPublic = (fpr: string) =>
    run(async () => {
      info = "";
      if (await api.exportKey(fpr, false)) info = "Öffentlicher Schlüssel exportiert.";
    });
  const exportSecret = (fpr: string) =>
    run(async () => {
      info = "";
      try {
        if (await api.exportKey(fpr, true, exportPw)) info = "Privater Schlüssel exportiert (mit Passphrase geschützt).";
      } finally {
        exportPw = exportPw2 = "";
        exportSecretFor = null;
      }
    });

  // Veröffentlichen des eigenen öffentlichen Schlüssels, nach Bestätigung.
  let confirmPublish = $state<string | null>(null);
  let published = $state<Record<string, api.PublishStatus>>({});
  const publish = (accId: string) =>
    run(async () => {
      confirmPublish = null;
      published = { ...published, [accId]: await api.publishKey(accId) };
    });

  // Ablegen von Schlüsseldateien: Die Pfade liest nur der Kern.
  onMount(() => {
    void run(load);
    void api.setKeyDrop(true);
    const un = api.onKeysDropped((e) => {
      results = e.results;
      error = e.errors.join(" ");
      void run(load);
    });
    return () => {
      void api.setKeyDrop(false);
      void un.then((f) => f());
    };
  });
</script>

{#snippet card(k: api.KeyInfo & { secret?: boolean; accountId?: string | null })}
  <div class="head">
    <strong>{k.userIds[0] ?? "(ohne Benutzerkennung)"}</strong>
    <span class="badge {k.status}">{keyStatusLabel[k.status]}</span>
    {#if k.secret}<span class="badge own">Eigener Schlüssel · {accountName(k.accountId ?? null)}</span>{/if}
  </div>
  {#each k.userIds.slice(1) as u (u)}<div class="hint">{u}</div>{/each}
  <code class="fpr">{fingerprint(k.fingerprint)}</code>
  <details>
    <summary>Details</summary>
    <dl>
      <dt>Verfahren</dt><dd>{k.algorithm}</dd>
      <dt>Erstellt</dt><dd>{fullDate(k.created)}</dd>
      <dt>Läuft ab</dt><dd>{k.expires ? fullDate(k.expires) : "nie"}</dd>
      <dt>Verschlüsseln</dt><dd>{k.canEncrypt ? "möglich" : "nicht möglich"}</dd>
      <dt>Signieren</dt><dd>{k.canSign ? "möglich" : "nicht möglich"}</dd>
      <dt>Adressen</dt><dd>{k.emails.join(", ") || "–"}</dd>
    </dl>
  </details>
  {#if k.problems.length}<div class="problems">{k.problems.join(" ")}</div>{/if}
{/snippet}

{#snippet deleteControls(k: api.StoredKey)}
  {#if confirmDelete === k.fingerprint}
    <button type="button" class="danger small" onclick={() => remove(k.fingerprint)}>
      {k.secret ? "Privaten Schlüssel endgültig löschen" : "Löschen"}
    </button>
    <button type="button" class="secondary small" onclick={() => (confirmDelete = null)}>Abbrechen</button>
    {#if k.secret}<span class="hint">Ohne Sicherung lassen sich damit verschlüsselte Nachrichten nicht mehr lesen.</span>{/if}
  {:else}
    <button type="button" class="secondary small" onclick={() => (confirmDelete = k.fingerprint)}>Löschen …</button>
  {/if}
{/snippet}

<div class="pane">
  <div class="bar">
    <div class="seg" role="radiogroup" aria-label="Ansicht">
      {#each VIEWS as v (v.id)}
        <button type="button" role="radio" aria-checked={view === v.id} class:on={view === v.id} onclick={() => (view = v.id)}>
          {v.label}{#if v.id === "eigene"}{` (${ownAll.length})`}{:else if v.id === "kontakte"}{` (${contactsAll.length})`}{/if}
        </button>
      {/each}
    </div>
    <span class="grow"></span>
    {#if view !== "online"}
      <label class="filter">
        <span class="sr-only">Filtern</span>
        <input type="search" bind:value={filter} placeholder="Name, Adresse oder Fingerabdruck" />
      </label>
    {/if}
  </div>

  <div class="body">
    <p class="hint intro">
      Öffentliche Schlüssel deiner Kontakte und deine eigenen privaten Schlüssel. Private Schlüssel
      werden einem Konto zugeordnet und nur für dieses Konto verwendet. Vergleiche den Fingerabdruck
      mit dem Inhaber, bevor du einem Schlüssel vertraust.
    </p>
  {#if results.length}
    <ul class="results" aria-label="Importergebnis">
      {#each results as r, i (i)}
        <li class:bad={r.action === "rejected"}>
          {r.info?.userIds[0] ?? "Schlüssel"}: {importActionLabel[r.action]}{#if r.secret} (privat){/if}
          {#if r.message}<span class="hint"> – {r.message}</span>{/if}
          {#if r.info && r.info.problems.length}<span class="hint"> – {r.info.problems.join(" ")}</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}


    {#if view === "online"}
  <section class="online" aria-label="Online suchen">
    <h3>Schlüssel online suchen</h3>
    <form class="row" onsubmit={(e) => { e.preventDefault(); search(); }}>
      <input type="email" bind:value={searchEmail} placeholder="name@example.org" aria-label="E-Mail-Adresse" />
      <button type="submit" disabled={busy || !searchEmail.includes("@")}>Suchen</button>
    </form>
    <p class="hint">
      Sucht im Web Key Directory der Domain und bei keys.openpgp.org. Dabei erfahren diese Server, nach
      welcher Adresse gesucht wird. Gefundene Schlüssel werden erst nach deiner Bestätigung übernommen.
    </p>
    {#if found}
      {#if found.length === 0}
        <p class="hint" data-testid="nichts-gefunden">Kein Schlüssel gefunden.</p>
      {/if}
      <ul class="keys">
        {#each found as k (k.fingerprint)}
          <li data-testid="gefunden">
            {@render card(k)}
            <div class="hint">Quelle: {k.sources.map((q) => keySourceLabel[q] ?? q).join(", ")}</div>
            <div class="actions">
              {#if k.stored}
                <span class="hint">Bereits übernommen.</span>
              {:else}
                <button type="button" class="small" onclick={() => takeOver(k.fingerprint)} disabled={busy}>Übernehmen</button>
                <span class="hint">Fingerabdruck vorher mit dem Inhaber vergleichen.</span>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
    {:else}
      {#if view !== "kontakte"}
  <h3>Eigene Schlüssel</h3>
  {#if accounts.length > 0}
    <div class="generate" data-testid="erzeugen">
      <label>Neues Schlüsselpaar für
        <select bind:value={genAccount} data-testid="erzeugen-konto">
          <option value="" disabled>Konto wählen</option>
          {#each accounts as a (a.id)}<option value={a.id}>{a.name} – {a.email}</option>{/each}
        </select>
      </label>
      {#if confirmGenerate}
        <span class="hint">Ed25519/Cv25519, gültig 3 Jahre, Adresse des Kontos. Der private Schlüssel bleibt im Tresor.</span>
        <button type="button" class="small" onclick={generate} disabled={busy} data-testid="erzeugen-ja">Erzeugen</button>
        <button type="button" class="secondary small" onclick={() => (confirmGenerate = false)}>Abbrechen</button>
      {:else}
        <button type="button" class="secondary small" disabled={busy || !genAccount} onclick={() => (confirmGenerate = true)} data-testid="erzeugen-start">Erzeugen …</button>
      {/if}
    </div>
  {/if}
  {#if info}<p class="hint" role="status">{info}</p>{/if}
  {#if own.length === 0}
    <p class="hint">Kein eigener privater Schlüssel{filter ? " passt zum Filter" : ""}.</p>
  {/if}
  <ul class="keys">
    {#each own as k (k.fingerprint)}
      <li data-testid="eigener-schluessel">
        {@render card(k)}
        <div class="actions">
          {#if k.accountId && k.canEncrypt}
            {#if confirmPublish === k.fingerprint}
              <button type="button" class="small" onclick={() => publish(k.accountId!)} disabled={busy}>Jetzt veröffentlichen</button>
              <button type="button" class="secondary small" onclick={() => (confirmPublish = null)}>Abbrechen</button>
              <span class="hint" data-testid="veroeffentlichen-hinweis">
                Der öffentliche Schlüssel und die Kontoadresse werden an keys.openpgp.org übertragen.
                Du erhältst dort eine Bestätigungsmail; erst danach ist der Schlüssel über die Adresse auffindbar.
              </span>
            {:else}
              <button type="button" class="secondary small" onclick={() => (confirmPublish = k.fingerprint)}>Veröffentlichen …</button>
            {/if}
          {/if}
          <button type="button" class="secondary small" onclick={() => exportPublic(k.fingerprint)} disabled={busy} data-testid="export-oeffentlich">Öffentlich exportieren …</button>
          <button type="button" class="secondary small" onclick={() => { exportSecretFor = k.fingerprint; exportPw = exportPw2 = ""; }} disabled={busy} data-testid="export-privat">Privat exportieren …</button>
          {@render deleteControls(k)}
        </div>
        {#if exportSecretFor === k.fingerprint}
          <form class="export" onsubmit={(e) => { e.preventDefault(); if (exportOk) exportSecret(k.fingerprint); }} data-testid="export-form">
            <p class="hint">Der private Schlüssel wird mit dieser Passphrase verschlüsselt. Bewahre Datei und Passphrase getrennt auf.</p>
            <label>Passphrase (mindestens 12 Zeichen)
              <input type="password" autocomplete="new-password" bind:value={exportPw} data-testid="export-pw" />
            </label>
            <label>Passphrase wiederholen
              <input type="password" autocomplete="new-password" bind:value={exportPw2} data-testid="export-pw2" />
            </label>
            {#if exportPw2 && exportPw !== exportPw2}<span class="hint" role="alert">Die Passphrasen stimmen nicht überein.</span>{/if}
            <div class="actions">
              <button type="submit" class="small" disabled={busy || !exportOk} data-testid="export-privat-ja">Exportieren …</button>
              <button type="button" class="secondary small" onclick={() => { exportSecretFor = null; exportPw = exportPw2 = ""; }}>Abbrechen</button>
            </div>
          </form>
        {/if}
        {#if k.accountId && published[k.accountId]}
          <ul class="published">
            {#each Object.entries(published[k.accountId]!.addresses) as [addr, st] (addr)}
              <li>{addr}: {publishStateLabel[st] ?? st}</li>
            {/each}
          </ul>
        {/if}
      </li>
    {/each}
  </ul>

      {/if}
      {#if view !== "eigene"}
  <h3>Schlüssel von Kontakten</h3>
  {#if contacts.length === 0}
    <p class="hint">Keine öffentlichen Schlüssel{filter ? " passen zum Filter" : ""}.</p>
  {/if}
  <ul class="keys">
    {#each contacts as k (k.fingerprint)}
      <li data-testid="kontakt-schluessel">
        {@render card(k)}
        <div class="actions">
          <button type="button" class="secondary small" onclick={() => exportPublic(k.fingerprint)} disabled={busy}>Exportieren …</button>
          {@render deleteControls(k)}
        </div>
      </li>
    {/each}
  </ul>

      {/if}
    {/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </div>

  <div class="foot">
  <div class="import">
    <label>Privaten Schlüssel zuordnen zu
      <select bind:value={accountId}>
        <option value="">(nur öffentliche Schlüssel importieren)</option>
        {#each accounts as a (a.id)}<option value={a.id}>{a.name} – {a.email}</option>{/each}
      </select>
    </label>
    <div class="actions">
      <button type="button" onclick={importFile} disabled={busy}>Aus Datei importieren …</button>
      <button type="button" class="secondary" onclick={() => (showText = !showText)} disabled={busy}>Text einfügen</button>
    </div>
    {#if showText}
      <label>Schlüssel (ASCII, „-----BEGIN PGP …“)
        <textarea bind:value={text} rows="6" spellcheck="false"></textarea>
      </label>
      <button type="button" onclick={importText} disabled={busy || !text.trim()}>Importieren</button>
    {/if}
    {#if needsPassphrase}
      <form class="pass" onsubmit={(e) => { e.preventDefault(); submitPassphrase(); }}>
        <label>Passphrase des privaten Schlüssels
          <!-- svelte-ignore a11y_autofocus -->
          <input type="password" bind:value={passphrase} required autocomplete="off" autofocus />
        </label>
        <p class="hint">Die Passphrase wird nur einmal zum Entsperren benötigt. Danach schützt der Tresor den Schlüssel.</p>
        <div class="actions">
          <button type="submit" disabled={busy}>Importieren</button>
          <button type="button" class="secondary" onclick={cancelPassphrase} disabled={busy}>Abbrechen</button>
        </div>
      </form>
    {/if}
  </div>
    <p class="drop hint">Schlüsseldateien (.asc, .gpg, .pgp, .key, .pub) kannst du auch auf dieses Fenster ziehen. So werden nur öffentliche Schlüssel übernommen.</p>
  </div>
</div>

<style>
  .pane {
    display: flex;
    flex-direction: column;
    min-height: 460px;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-5);
    border-bottom: 1px solid var(--line);
  }
  .grow {
    flex: 1;
  }
  .seg {
    display: inline-flex;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    overflow: hidden;
  }
  .seg button {
    all: unset;
    padding: 4px 14px;
    font-size: var(--fs-s);
    border-right: 1px solid var(--line-strong);
    cursor: pointer;
    color: var(--text);
  }
  .seg button:last-child {
    border-right: 0;
  }
  .seg button.on {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .seg button:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: -2px;
  }
  .filter input {
    width: 260px;
    border-radius: var(--radius-pill);
    padding: 4px 12px;
    background: var(--bg-subtle);
    border-color: transparent;
  }
  .body {
    flex: 1;
    padding: var(--sp-3) var(--sp-5) var(--sp-4);
    display: grid;
    align-content: start;
    gap: var(--sp-2);
  }
  .intro {
    margin: 0 0 var(--sp-1);
  }
  .foot {
    border-top: 1px solid var(--line);
    padding: var(--sp-3) var(--sp-5);
    background: var(--bg-toolbar);
  }
  .generate {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-2);
  }
  .export {
    display: grid;
    gap: var(--sp-2);
    margin-top: var(--sp-2);
    max-width: 420px;
  }
  .export p {
    margin: 0;
  }
  .import {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-2) var(--sp-3);
  }
  .import > label:first-child {
    flex: 1;
    min-width: 260px;
  }
  .import > label,
  .import > form,
  .import > button {
    flex-basis: 100%;
  }
  .import > label:first-child,
  .import > .actions {
    flex-basis: auto;
  }
  textarea {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }
  .pass {
    border-left: 3px solid var(--accent);
    padding-left: var(--sp-3);
  }
  ul.keys,
  ul.results {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
  }
  ul.results {
    gap: var(--sp-1);
  }
  ul.results li.bad {
    color: var(--danger);
  }
  ul.keys li {
    border-top: 1px solid var(--line);
    padding: var(--sp-3) var(--sp-2);
    display: grid;
    gap: var(--sp-1);
  }
  ul.keys li:first-child {
    border-top: 0;
  }
  .head {
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    flex-wrap: wrap;
  }
  .fpr {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    color: var(--text-2);
    letter-spacing: 0.02em;
    overflow-wrap: anywhere;
  }
  .badge {
    font-size: var(--fs-xs);
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    font-weight: 500;
  }
  .badge.valid {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .badge.revoked,
  .badge.expired,
  .badge.weak {
    background: var(--danger-bg);
    color: var(--danger);
  }
  .badge.own {
    background: var(--accent-soft);
    color: var(--link);
  }
  .online {
    display: grid;
    gap: var(--sp-2);
  }
  h3 {
    margin: var(--sp-3) 0 0;
    font-size: var(--fs-m);
  }
  .row {
    display: flex;
    gap: var(--sp-2);
  }
  .row input {
    flex: 1;
  }
  details summary {
    cursor: pointer;
    font-size: var(--fs-s);
    color: var(--link);
    width: max-content;
  }
  details dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 2px var(--sp-3);
    margin: var(--sp-1) 0;
    font-size: var(--fs-s);
  }
  details dt {
    color: var(--text-2);
  }
  details dd {
    margin: 0;
  }
  ul.published {
    margin: var(--sp-1) 0 0;
    padding-left: var(--sp-4);
    font-size: var(--fs-s);
  }
  .problems {
    font-size: var(--fs-s);
    color: var(--danger);
  }
</style>
