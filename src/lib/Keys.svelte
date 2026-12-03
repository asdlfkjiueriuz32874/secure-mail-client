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
  const own = $derived(keys.filter((k) => k.secret && matches(k)));
  const contacts = $derived(keys.filter((k) => !k.secret && matches(k)));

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

<section>
  <h2>OpenPGP-Schlüssel</h2>
  <p class="hint">
    Öffentliche Schlüssel deiner Kontakte und deine eigenen privaten Schlüssel. Private Schlüssel
    werden einem Konto zugeordnet und nur für dieses Konto verwendet. Vergleiche den Fingerabdruck
    mit dem Inhaber, bevor du einem Schlüssel vertraust.
  </p>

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

  <p class="drop hint">Schlüsseldateien (.asc, .gpg, .pgp, .key, .pub) kannst du auch auf dieses Fenster ziehen. So werden nur öffentliche Schlüssel übernommen.</p>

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

  <label class="filter">Filtern <input bind:value={filter} placeholder="Name, Adresse oder Fingerabdruck" /></label>

  <h3>Eigene Schlüssel</h3>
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
          {@render deleteControls(k)}
        </div>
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

  <h3>Schlüssel von Kontakten</h3>
  {#if contacts.length === 0}
    <p class="hint">Keine öffentlichen Schlüssel{filter ? " passen zum Filter" : ""}.</p>
  {/if}
  <ul class="keys">
    {#each contacts as k (k.fingerprint)}
      <li data-testid="kontakt-schluessel">
        {@render card(k)}
        <div class="actions">{@render deleteControls(k)}</div>
      </li>
    {/each}
  </ul>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  .import {
    display: grid;
    gap: 0.6rem;
    margin-bottom: 0.75rem;
  }
  textarea {
    font-family: ui-monospace, monospace;
    font-size: 0.8rem;
    padding: 0.5rem;
    border: 1px solid #c4cad1;
    border-radius: 6px;
  }
  .pass {
    border-left: 3px solid #1f5fbf;
    padding-left: 0.6rem;
  }
  ul.keys,
  ul.results {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.6rem;
  }
  ul.results li.bad {
    color: #b3261e;
  }
  ul.keys li {
    border-top: 1px solid #e7ebf0;
    padding-top: 0.5rem;
    display: grid;
    gap: 0.2rem;
  }
  .head {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    flex-wrap: wrap;
  }
  .fpr {
    font-size: 0.85rem;
    letter-spacing: 0.02em;
    overflow-wrap: anywhere;
  }
  .badge {
    font-size: 0.75rem;
    padding: 0.05rem 0.4rem;
    border-radius: 4px;
    background: #e7ebf0;
  }
  .badge.valid {
    background: #e3f3e8;
    color: #1e7a3c;
  }
  .badge.revoked,
  .badge.expired,
  .badge.weak {
    background: #fbeeee;
    color: #b3261e;
  }
  .badge.own {
    background: #dbe7f7;
    color: #1f5fbf;
  }
  .online {
    display: grid;
    gap: 0.4rem;
    margin: 0.75rem 0;
    padding: 0.6rem 0.75rem;
    border: 1px solid #e7ebf0;
    border-radius: 6px;
  }
  .online h3,
  h3 {
    margin: 0.75rem 0 0.25rem;
    font-size: 1rem;
  }
  .row {
    display: flex;
    gap: 0.5rem;
  }
  .row input {
    flex: 1;
  }
  .filter {
    display: grid;
    gap: 0.2rem;
  }
  details dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 0.1rem 0.75rem;
    margin: 0.3rem 0;
    font-size: 0.85rem;
  }
  details dd {
    margin: 0;
  }
  .actions {
    display: flex;
    gap: 0.4rem;
    align-items: center;
    flex-wrap: wrap;
  }
  ul.published {
    margin: 0.2rem 0 0;
    padding-left: 1rem;
    font-size: 0.85rem;
  }
  .problems {
    font-size: 0.85rem;
    color: #b3261e;
  }
  .small {
    padding: 0.2rem 0.55rem;
    font-size: 0.85rem;
  }
</style>
