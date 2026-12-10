<script lang="ts">
  // Kontaktbereich: Ansehen, Anlegen, Bearbeiten, Löschen; bei Konflikt
  // beide Fassungen. Felder, die hier nicht bearbeitet werden (Foto,
  // Anschrift, Geburtstag …), bleiben auf dem Server erhalten.
  import * as api from "./api";
  import { fingerprint as fmtFp, initials } from "./format";
  import Icon from "./Icon.svelte";
  import { collectionColor } from "./davcolors";

  let {
    itemId,
    creating,
    books,
    oncompose,
    onchanged,
    ondeleted,
    oncancel,
    onnotice = () => {},
  }: {
    itemId: number | null;
    creating: boolean;
    books: api.DavCollection[];
    oncompose: (address: string) => void;
    onchanged: (id: number | null) => void;
    /** Feature 46: Kontakt gelöscht (die Ansicht wählt das nächste Element);
     *  ohne Angabe wie `onchanged(null)`. */
    ondeleted?: (id: number) => void;
    oncancel: () => void;
    onnotice?: (msg: string) => void;
  } = $props();

  const KINDS: { id: api.EntryKind; label: string }[] = [
    { id: "home", label: "Privat" },
    { id: "work", label: "Arbeit" },
    { id: "cell", label: "Mobil" },
    { id: "other", label: "Sonstige" },
  ];
  const kindLabel = (k: api.EntryKind) => KINDS.find((x) => x.id === k)?.label ?? "Sonstige";

  let item = $state<Extract<api.ItemView, { kind: "contact" }> | null>(null);
  // Feature 29: Adressbuch des Kontakts mit seiner Farbe.
  const book = $derived(item ? books.find((b) => b.id === item!.collectionId) : undefined);
  let editing = $state(false);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let confirmDelete = $state(false);

  let given = $state("");
  let family = $state("");
  let org = $state("");
  let note = $state("");
  let emails = $state<api.ContactEntry[]>([]);
  let phones = $state<api.ContactEntry[]>([]);
  let bookId = $state<number | null>(null);

  // OpenPGP-Schlüssel (vCard KEY): Bearbeitungsliste und lokaler Schlüsselbund.
  type KeyEdit = { keep?: number; fingerprint?: string; label: string };
  let keyEdits = $state<KeyEdit[]>([]);
  let keyOrig = "";
  let ring = $state<api.StoredKey[]>([]);
  let addKey = $state("");
  async function loadRing() {
    try {
      ring = await api.listKeys();
    } catch {
      ring = [];
    }
  }
  const short = (fp: string) => fmtFp(fp).split(" ").slice(-4).join(" ");
  function keyLabel(k: api.ContactKeyView): string {
    if (k.uri) return `Verweis: ${k.uri}`;
    if (!k.openpgp) return "Anderer Schlüssel (kein OpenPGP)";
    if (!k.fingerprint) return "Schlüssel nicht lesbar";
    return `${k.userIds[0] ?? "ohne Kennung"} · ${short(k.fingerprint)}`;
  }
  /** Abgleich mit dem lokalen Schlüsselbund. */
  function keyStatus(k: api.ContactKeyView, contactEmails: string[]): { text: string; importable: boolean } {
    if (k.uri) return { text: "Wird nicht automatisch abgerufen.", importable: false };
    if (!k.openpgp || !k.fingerprint) return { text: "Wird beim Speichern unverändert übernommen.", importable: false };
    if (k.secret) return { text: "Enthält einen privaten Schlüssel und wird nicht übernommen.", importable: false };
    const fp = k.fingerprint.toUpperCase();
    if (ring.some((r) => r.fingerprint.toUpperCase() === fp)) return { text: "Im Schlüsselbund.", importable: false };
    const mails = new Set([...contactEmails, ...k.emails].map((e) => e.toLowerCase()));
    const other = ring.find((r) => r.emails.some((e) => mails.has(e.toLowerCase())));
    if (other)
      return {
        text: `Abweichend: Der Schlüsselbund hat für diese Adresse den Schlüssel ${short(other.fingerprint)}.`,
        importable: true,
      };
    return { text: "Nicht im Schlüsselbund.", importable: true };
  }
  async function importKey(index: number) {
    if (!item) return;
    error = "";
    info = "";
    try {
      const o = await api.davContactKeyImport(item.id, index);
      const r = o.results[0];
      info = r?.message ?? "Schlüssel in den Schlüsselbund übernommen.";
      await loadRing();
    } catch (e) {
      error = api.errorText(e);
    }
  }
  const ringChoices = $derived(
    ring
      .filter((r) => !keyEdits.some((k) => k.fingerprint?.toUpperCase() === r.fingerprint.toUpperCase()))
      .map((r) => {
        const match = r.emails.some((e) => emails.some((m) => m.value.trim().toLowerCase() === e.toLowerCase()));
        return { fp: r.fingerprint, match, label: `${r.userIds[0] ?? "ohne Kennung"} · ${short(r.fingerprint)}` };
      })
      .sort((a, b) => Number(b.match) - Number(a.match)),
  );
  function addFromRing() {
    const c = ringChoices.find((x) => x.fp === addKey);
    if (!c) return;
    keyEdits = [...keyEdits, { fingerprint: c.fp, label: c.label }];
    addKey = "";
  }

  function fill(v: api.ContactView | null) {
    given = v?.given ?? "";
    family = v?.family ?? "";
    org = v?.org ?? "";
    note = v?.note ?? "";
    emails = v ? v.emails.map((e) => ({ ...e })) : [{ kind: "home", value: "" }];
    phones = v ? v.phones.map((e) => ({ ...e })) : [];
    const ke = (v?.keys ?? []).map((k) => ({ keep: k.index, label: keyLabel(k) }));
    keyEdits = ke;
    keyOrig = JSON.stringify(ke.map((k) => k.keep));
    addKey = "";
    void loadRing();
  }

  async function load(id: number) {
    error = "";
    try {
      const v = await api.davItem(id);
      if (v.kind === "contact") {
        item = v;
        if (v.server?.keys?.length) void loadRing();
      }
    } catch (e) {
      error = api.errorText(e);
    }
  }

  $effect(() => {
    confirmDelete = false;
    error = "";
    if (itemId !== null) {
      editing = false;
      item = null;
      void load(itemId);
    } else if (creating) {
      item = null;
      editing = true;
      fill(null);
      bookId = books.find((b) => b.enabled)?.id ?? books[0]?.id ?? null;
    } else {
      item = null;
      editing = false;
    }
  });

  function startEdit() {
    if (!item?.server || item.mine) return;
    fill(item.server);
    editing = true;
  }

  async function save() {
    error = "";
    info = "";
    if (!given.trim() && !family.trim() && !org.trim()) {
      error = "Bitte einen Namen oder eine Organisation eingeben.";
      return;
    }
    const coll = item?.collectionId ?? bookId;
    if (coll === null) return;
    busy = true;
    try {
      const r = await api.davSaveContact(coll, item?.id ?? null, {
        given,
        family,
        org,
        note,
        emails: emails.filter((e) => e.value.trim()),
        phones: phones.filter((p) => p.value.trim()),
        keys:
          JSON.stringify(keyEdits.map((k) => k.keep ?? k.fingerprint)) === keyOrig
            ? null
            : keyEdits.map((k) => (k.keep !== undefined ? { keep: k.keep } : { fingerprint: k.fingerprint })),
      });
      editing = false;
      onchanged(r.id);
      await load(r.id);
      info = api.outcomeText(r.outcome);
    } catch (e) {
      error = api.errorText(e);
      if (item) {
        await load(item.id);
        if (item?.mine) editing = false;
      }
    } finally {
      busy = false;
    }
  }

  /** Entf-Taste in der Kontaktliste: wie der Papierkorb-Knopf (erst
   *  nachfragen, dann löschen). */
  export function requestDelete() {
    if (!item || editing || busy) return;
    void remove();
  }

  async function remove() {
    if (!item) return;
    if (!confirmDelete) {
      confirmDelete = true;
      return;
    }
    busy = true;
    error = "";
    try {
      const id = item.id;
      const o = await api.davDeleteItem(id);
      if (ondeleted) ondeleted(id);
      else onchanged(null);
      if (o === "queued") onnotice("Server nicht erreichbar: Das Löschen ist vorgemerkt und wird automatisch gesendet.");
    } catch (e) {
      error = api.errorText(e);
      await load(item.id);
    } finally {
      busy = false;
      confirmDelete = false;
    }
  }

  async function discard() {
    if (!item) return;
    busy = true;
    error = "";
    info = "";
    try {
      const id = item.id;
      await api.davDiscardPending(id);
      if (item.pending === "create") onchanged(null);
      else {
        onchanged(id);
        await load(id);
      }
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function resolve(keepMine: boolean) {
    if (!item) return;
    busy = true;
    error = "";
    try {
      const id = item.id;
      const o = await api.davResolveConflict(id, keepMine);
      onchanged(id);
      await load(id);
      info = api.outcomeText(o);
    } catch (e) {
      error = api.errorText(e);
      await load(item.id);
    } finally {
      busy = false;
    }
  }
</script>

<section class="panel" aria-label="Kontakt">
  <div class="toolbar" role="toolbar" aria-label="Kontakt" data-tauri-drag-region>
    {#if item && !editing}
      <button type="button" class="iconbtn" aria-label="Bearbeiten" title="Bearbeiten" aria-disabled={item.mine ? "true" : undefined} onclick={startEdit} data-testid="kontakt-bearbeiten">
        <Icon name="edit" />
      </button>
      <button type="button" class="iconbtn" class:danger={confirmDelete} disabled={busy} onclick={remove} title="Löschen" data-testid="kontakt-loeschen">
        <Icon name="trash" />
        <span class="sr-only">{confirmDelete ? "Löschen bestätigen" : "Löschen …"}</span>
      </button>
    {/if}
  </div>

  <div class="body">
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if info}<p class="info" role="status">{info}</p>{/if}
    {#if item?.pending && !editing}
      <div class="queued" role="status">
        <p class="pill"><Icon name="sync" size="s" /> {item.pending === "delete" ? "Löschen" : "Änderung"} wartet auf den Server</p>
        {#if item.pendingError}<p class="hint">Letzter Versuch: {item.pendingError}</p>{/if}
        <button type="button" class="link" disabled={busy} onclick={discard} data-testid="verwerfen">Lokale Änderung verwerfen</button>
      </div>
    {/if}
    {#if confirmDelete}
      <p class="warning" role="status">Kontakt wirklich löschen? Er wird auch auf dem Server gelöscht. Erneut auf den Papierkorb klicken.</p>
    {/if}

    {#if editing}
      <form onsubmit={(e) => { e.preventDefault(); void save(); }}>
        <h2>{item ? "Kontakt bearbeiten" : "Neuer Kontakt"}</h2>
        <div class="row">
          <label>Vorname <input bind:value={given} maxlength="200" data-testid="vorname" /></label>
          <label>Nachname <input bind:value={family} maxlength="200" data-testid="nachname" /></label>
        </div>
        <label>Organisation <input bind:value={org} maxlength="200" /></label>
        <fieldset>
          <legend>E-Mail</legend>
          {#each emails as e, i (i)}
            <div class="entry">
              <select bind:value={e.kind} aria-label="Art">
                {#each KINDS as k (k.id)}<option value={k.id}>{k.label}</option>{/each}
              </select>
              <input type="email" bind:value={e.value} maxlength="254" aria-label="E-Mail-Adresse" />
              <button type="button" class="iconbtn" aria-label="Entfernen" onclick={() => (emails = emails.filter((_, j) => j !== i))}><Icon name="minus" /></button>
            </div>
          {/each}
          <button type="button" class="link" onclick={() => (emails = [...emails, { kind: "home", value: "" }])}>E-Mail hinzufügen</button>
        </fieldset>
        <fieldset>
          <legend>Telefon</legend>
          {#each phones as p, i (i)}
            <div class="entry">
              <select bind:value={p.kind} aria-label="Art">
                {#each KINDS as k (k.id)}<option value={k.id}>{k.label}</option>{/each}
              </select>
              <input type="tel" bind:value={p.value} maxlength="50" aria-label="Telefonnummer" />
              <button type="button" class="iconbtn" aria-label="Entfernen" onclick={() => (phones = phones.filter((_, j) => j !== i))}><Icon name="minus" /></button>
            </div>
          {/each}
          <button type="button" class="link" onclick={() => (phones = [...phones, { kind: "cell", value: "" }])}>Telefon hinzufügen</button>
        </fieldset>
        <label>Notiz <textarea bind:value={note} rows="4" maxlength="10000"></textarea></label>
        <fieldset data-testid="kontakt-schluessel-bearbeiten">
          <legend>OpenPGP-Schlüssel</legend>
          {#each keyEdits as k, i (i)}
            <div class="entry">
              <span class="val keyval">{k.label}</span>
              <button type="button" class="iconbtn" aria-label={`Schlüssel ${k.label} entfernen`} onclick={() => (keyEdits = keyEdits.filter((_, j) => j !== i))}><Icon name="minus" /></button>
            </div>
          {/each}
          {#if ringChoices.length}
            <label for="schluessel-aus-bund">Schlüssel aus dem Schlüsselbund hinzufügen</label>
            <div class="entry">
              <select id="schluessel-aus-bund" bind:value={addKey} data-testid="schluessel-auswahl">
                <option value="">Bitte wählen …</option>
                {#each ringChoices as c (c.fp)}<option value={c.fp}>{c.label}{c.match ? " (passt zur Adresse)" : ""}</option>{/each}
              </select>
              <button type="button" class="small secondary" disabled={!addKey} onclick={addFromRing}>Hinzufügen</button>
            </div>
          {:else if keyEdits.length === 0}
            <p class="hint">Im Schlüsselbund sind keine Schlüssel.</p>
          {/if}
        </fieldset>
        {#if !item}
          <label>Adressbuch
            <select bind:value={bookId}>
              {#each books as b (b.id)}<option value={b.id}>{b.name}</option>{/each}
            </select>
          </label>
        {/if}
        <div class="actions">
          <button type="submit" disabled={busy}>{busy ? "Wird gespeichert …" : "Speichern"}</button>
          <button type="button" class="secondary" onclick={() => (item ? (editing = false) : oncancel())}>Abbrechen</button>
        </div>
        <p class="hint">Wird direkt auf dem Server gespeichert. Foto, Anschrift und weitere Angaben bleiben unverändert.</p>
      </form>
    {:else if item}
      {#if item.mine}
        <div class="conflict" role="alert">
          <p class="pill warn"><Icon name="warning" size="s" /> Konflikt: Der Kontakt wurde inzwischen auf dem Server geändert.</p>
          <div class="versions">
            <section>
              <h3>Auf dem Server</h3>
              {#if item.server}
                <p class="v-title">{item.server.fullName}</p>
                {#each item.server.emails as e (e.value)}<p class="v-meta">{e.value}</p>{/each}
                {#each item.server.phones as p (p.value)}<p class="v-meta">{p.value}</p>{/each}
              {:else}<p class="hint">Auf dem Server gelöscht.</p>{/if}
            </section>
            <section>
              <h3>Deine Änderung</h3>
              <p class="v-title">{item.mine.fullName}</p>
              {#each item.mine.emails as e (e.value)}<p class="v-meta">{e.value}</p>{/each}
              {#each item.mine.phones as p (p.value)}<p class="v-meta">{p.value}</p>{/each}
            </section>
          </div>
          <div class="actions">
            <button type="button" disabled={busy} onclick={() => resolve(true)}>Meine Fassung übernehmen</button>
            <button type="button" class="secondary" disabled={busy} onclick={() => resolve(false)}>Serverfassung behalten</button>
          </div>
        </div>
      {/if}
      {#if item.server}
        {@const v = item.server}
        <div class="card">
          <span class="av" aria-hidden="true">{initials(v.fullName)}</span>
          <h1>{v.fullName || "(ohne Namen)"}</h1>
          {#if v.org}<p class="org">{v.org}</p>{/if}
          {#if book}
            <p class="bookname" data-testid="kontakt-adressbuch">
              <span class="swatch" style:--cal-color={collectionColor(book)} aria-hidden="true"></span>{book.name}
            </p>
          {/if}
        </div>
        {#if v.emails.length}
          <dl>
            {#each v.emails as e (e.value)}
              <dt>{kindLabel(e.kind)}</dt>
              <dd>
                <span class="val">{e.value}</span>
                <button type="button" class="iconbtn" aria-label={`E-Mail an ${e.value} schreiben`} title="E-Mail schreiben" onclick={() => oncompose(e.value)}>
                  <Icon name="compose" />
                </button>
              </dd>
            {/each}
          </dl>
        {/if}
        {#if v.phones.length}
          <dl>
            {#each v.phones as p (p.value)}
              <dt>{kindLabel(p.kind)}</dt>
              <dd><span class="val">{p.value}</span></dd>
            {/each}
          </dl>
        {/if}
        {#if v.keys?.length}
          <h2 class="keyhead">OpenPGP-Schlüssel</h2>
          <ul class="keys" data-testid="kontakt-schluessel">
            {#each v.keys as k (k.index)}
              {@const st = keyStatus(k, v.emails.map((e) => e.value))}
              <li>
                <span class="val">{keyLabel(k)}</span>
                {#if k.fingerprint}<code class="fp">{fmtFp(k.fingerprint)}</code>{/if}
                <span class="hint">{st.text}</span>
                {#if st.importable && !item.mine}
                  <button type="button" class="small secondary" onclick={() => importKey(k.index)} data-testid="schluessel-uebernehmen">In Schlüsselbund übernehmen</button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
        {#if v.note}<pre class="note">{v.note}</pre>{/if}
      {:else}
        <p class="hint">Dieser Eintrag kann nicht gelesen werden.</p>
      {/if}
    {:else if itemId !== null}
      <p class="hint">Wird geladen …</p>
    {:else}
      <p class="hint empty">Kein Kontakt ausgewählt.</p>
    {/if}
  </div>
</section>

<style>
  .keyhead {
    font-size: var(--fs-s);
    font-weight: 600;
    color: var(--text-2);
    margin: var(--sp-3) 0 var(--sp-1);
  }
  .keys {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--sp-2);
  }
  .keys li {
    display: grid;
    gap: 2px;
    justify-items: start;
  }
  .keys .fp {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .keyval {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .panel {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-content);
  }
  .toolbar {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    padding: 0 var(--sp-3);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  .iconbtn.danger {
    color: var(--danger);
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: var(--sp-5) var(--sp-6);
    display: grid;
    align-content: start;
    gap: var(--sp-4);
    max-width: 640px;
    width: 100%;
    box-sizing: border-box;
    margin: 0 auto;
  }
  .empty {
    text-align: center;
    margin-top: var(--sp-6);
  }
  form {
    display: grid;
    gap: var(--sp-3);
  }
  h1 {
    margin: 0;
    font-size: var(--fs-title);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }
  h3 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--text-2);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
  }
  .entry {
    display: grid;
    grid-template-columns: 110px 1fr auto;
    gap: var(--sp-2);
    align-items: center;
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .card {
    display: grid;
    justify-items: center;
    gap: var(--sp-2);
    text-align: center;
  }
  .av {
    width: 72px;
    height: 72px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 26px;
    font-weight: 600;
    background: var(--sel-inactive);
    color: var(--text);
  }
  .org {
    margin: 0;
    color: var(--text-2);
  }
  .bookname {
    margin: 0;
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  dl {
    display: grid;
    grid-template-columns: 90px 1fr;
    gap: var(--sp-2) var(--sp-3);
    margin: 0;
    padding: var(--sp-3) 0;
    border-top: 1px solid var(--line);
  }
  dt {
    font-size: var(--fs-s);
    color: var(--text-2);
    text-align: right;
    align-self: center;
  }
  dd {
    margin: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
  }
  .val {
    overflow: hidden;
    text-overflow: ellipsis;
    user-select: text;
  }
  .note {
    margin: 0;
    padding-top: var(--sp-3);
    border-top: 1px solid var(--line);
    white-space: pre-wrap;
    font: inherit;
    line-height: var(--lh);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    justify-self: start;
    margin: 0;
    padding: 3px 10px;
    border-radius: var(--radius-pill);
    font-size: var(--fs-s);
    background: var(--bg-subtle);
  }
  .pill.warn {
    background: var(--warn-bg);
    color: var(--warn);
  }
  .queued {
    display: grid;
    gap: var(--sp-1);
    justify-items: start;
  }
  .queued .hint {
    margin: 0;
  }
  .conflict {
    display: grid;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-m);
  }
  .versions {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-3);
  }
  .v-title {
    margin: 0;
    font-weight: 600;
  }
  .v-meta {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
</style>
