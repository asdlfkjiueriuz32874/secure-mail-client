<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import { fingerprint, fullDate, importActionLabel, keyStatusLabel } from "./format";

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

  onMount(() => void run(load));
</script>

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

  {#if keys.length === 0}
    <p class="hint">Noch keine Schlüssel.</p>
  {/if}
  <ul class="keys">
    {#each keys as k (k.fingerprint)}
      <li>
        <div class="head">
          <strong>{k.userIds[0] ?? "(ohne Benutzerkennung)"}</strong>
          <span class="badge {k.status}">{keyStatusLabel[k.status]}</span>
          {#if k.secret}<span class="badge own">Eigener Schlüssel · {accountName(k.accountId)}</span>{/if}
        </div>
        {#each k.userIds.slice(1) as u (u)}<div class="hint">{u}</div>{/each}
        <code class="fpr">{fingerprint(k.fingerprint)}</code>
        <div class="hint">
          {k.algorithm} · erstellt {fullDate(k.created)}{#if k.expires} · läuft ab {fullDate(k.expires)}{/if}
          · {k.canEncrypt ? "verschlüsseln möglich" : "nicht zum Verschlüsseln"}
          · {k.canSign ? "signieren möglich" : "nicht zum Signieren"}
        </div>
        {#if k.problems.length}<div class="problems">{k.problems.join(" ")}</div>{/if}
        <div class="actions">
          {#if confirmDelete === k.fingerprint}
            <button type="button" class="danger small" onclick={() => remove(k.fingerprint)}>
              {k.secret ? "Privaten Schlüssel endgültig löschen" : "Löschen"}
            </button>
            <button type="button" class="secondary small" onclick={() => (confirmDelete = null)}>Abbrechen</button>
            {#if k.secret}<span class="hint">Ohne Sicherung lassen sich damit verschlüsselte Nachrichten nicht mehr lesen.</span>{/if}
          {:else}
            <button type="button" class="secondary small" onclick={() => (confirmDelete = k.fingerprint)}>Löschen …</button>
          {/if}
        </div>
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
  .problems {
    font-size: 0.85rem;
    color: #b3261e;
  }
  .small {
    padding: 0.2rem 0.55rem;
    font-size: 0.85rem;
  }
</style>
