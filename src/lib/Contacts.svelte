<script lang="ts">
  // Kontakte: Seitenleiste (Adressbücher je DAV-Konto) | Liste (A–Z, Filter)
  // | Zieh-Griff | Kontaktbereich. Raster und Breite wie bei Mail.
  import { onMount, tick } from "svelte";
  import * as api from "./api";
  import { initials, nextAfterRemoval } from "./format";
  import { prefs, LIST_DEFAULT, LIST_MAX, LIST_MIN } from "./prefs.svelte";
  import ContactPanel from "./ContactPanel.svelte";
  import DavSidebar from "./DavSidebar.svelte";
  import Icon from "./Icon.svelte";
  import type { Mode } from "./ModeSwitch.svelte";
  import Splitter from "./Splitter.svelte";
  import { collectionColor } from "./davcolors";

  let {
    onmode,
    onsettings = () => {},
    onlock = () => {},
    oncompose = () => {},
  }: {
    onmode: (m: Mode) => void;
    onsettings?: () => void;
    onlock?: () => void;
    /** Neue Mail an diese Adresse. */
    oncompose?: (address: string) => void;
  } = $props();

  let accounts = $state<api.DavAccount[]>([]);
  let collections = $state<api.DavCollection[]>([]);
  let contacts = $state<api.ContactRow[]>([]);
  let syncing = $state<Set<string>>(new Set());
  let error = $state("");
  let notice = $state("");
  let filter = $state("");
  let selected = $state<{ kind: "item"; id: number } | { kind: "new" } | null>(null);

  const books = $derived(collections.filter((c) => c.kind === "addressbook"));
  // Feature 29: Farbe des Adressbuchs je Zeile.
  const bookOf = (id: number) => books.find((b) => b.id === id);

  const shown = $derived.by(() => {
    const f = filter.trim().toLowerCase();
    return f ? contacts.filter((c) => c.name.toLowerCase().includes(f) || c.subtitle.toLowerCase().includes(f)) : contacts;
  });

  /** Gruppen nach Anfangsbuchstaben. */
  const groups = $derived.by(() => {
    const out: { letter: string; items: api.ContactRow[] }[] = [];
    for (const c of shown) {
      const first = (c.name.trim()[0] ?? "#").toLocaleUpperCase("de");
      const letter = /\p{L}/u.test(first) ? first.normalize("NFD")[0]! : "#";
      const last = out[out.length - 1];
      if (last && last.letter === letter) last.items.push(c);
      else out.push({ letter, items: [c] });
    }
    return out;
  });

  async function load() {
    try {
      [accounts, collections, contacts] = await Promise.all([
        api.davListAccounts(),
        api.davListCollections(),
        api.davContacts(),
      ]);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function toggle(c: api.DavCollection) {
    try {
      await api.davSetCollectionEnabled(c.id, !c.enabled);
      await load();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function syncAll() {
    error = "";
    for (const a of accounts) {
      try {
        await api.davSync(a.id);
      } catch (e) {
        error = `${a.name}: ${api.errorText(e)}`;
      }
    }
  }

  let listEl = $state<HTMLUListElement | null>(null);
  const selectedId = $derived(selected?.kind === "item" ? selected.id : null);

  // Mehrfachauswahl: Umschalt (Bereich), Strg/⌘ (einzeln), Strg/⌘+A,
  // Esc hebt auf, Entf löscht nach Bestätigung.
  let marked = $state<number[]>([]);
  let anchor = $state<number | null>(null);
  let confirmMany = $state(false);
  let deleting = $state(false);
  let panelRef = $state<{ requestDelete: () => void } | null>(null);
  const isSel = (id: number) => (marked.length > 0 ? marked.includes(id) : id === selectedId);

  function toggleMark(id: number) {
    const base = marked.length === 0 && selectedId !== null ? [selectedId] : marked;
    marked = base.includes(id) ? base.filter((x) => x !== id) : [...base, id];
    anchor = id;
    confirmMany = false;
  }
  function range(to: number) {
    const from = anchor ?? selectedId ?? to;
    const a = shown.findIndex((c) => c.id === from);
    const b = shown.findIndex((c) => c.id === to);
    if (a < 0 || b < 0) return;
    marked = shown.slice(Math.min(a, b), Math.max(a, b) + 1).map((c) => c.id);
    confirmMany = false;
  }
  function rowClick(e: MouseEvent, id: number) {
    if (e.ctrlKey || e.metaKey) toggleMark(id);
    else if (e.shiftKey) range(id);
    else {
      marked = [];
      anchor = id;
      confirmMany = false;
      selected = { kind: "item", id };
    }
  }

  async function removeMany() {
    if (!confirmMany) {
      confirmMany = true;
      return;
    }
    deleting = true;
    error = "";
    const ids = marked;
    // Feature 46: danach das Element nach der letzten gelöschten Position.
    const next = nextAfterRemoval(
      shown.map((c) => c.id),
      ids,
    );
    let queued = 0;
    const failed: string[] = [];
    for (const id of ids) {
      try {
        if ((await api.davDeleteItem(id)) === "queued") queued++;
      } catch (e) {
        failed.push(api.errorText(e));
      }
    }
    deleting = false;
    confirmMany = false;
    marked = [];
    selected = null;
    if (failed.length) error = `${failed.length} Kontakte nicht gelöscht: ${failed[0]}`;
    else if (queued) notice = `Server nicht erreichbar: ${queued} Löschungen sind vorgemerkt und werden automatisch gesendet.`;
    await load();
    await selectAfter(next);
  }

  /** Feature 46: nächsten Kontakt wählen, fokussieren und sichtbar machen. */
  async function selectAfter(next: number | null) {
    if (next !== null && shown.some((c) => c.id === next)) {
      anchor = next;
      selected = { kind: "item", id: next };
      await tick();
      const el = listEl?.querySelector<HTMLElement>(`[data-id="${next}"]`);
      el?.focus();
      el?.scrollIntoView?.({ block: "nearest" });
    } else {
      await tick();
      listEl?.querySelector<HTMLElement>('[role="option"]')?.focus();
    }
  }

  function key(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.shiftKey && e.key.toLowerCase() === "a") {
      e.preventDefault();
      marked = shown.map((c) => c.id);
      return;
    }
    if (e.key === "Escape" && marked.length > 0) {
      e.preventDefault();
      marked = [];
      confirmMany = false;
      return;
    }
    if ((e.key === "Delete" || e.key === "Backspace") && !e.altKey && !mod) {
      e.preventDefault();
      if (marked.length > 1) void removeMany();
      else panelRef?.requestDelete();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const focused = (document.activeElement as HTMLElement | null)?.dataset?.id;
    const from = e.shiftKey && focused ? Number(focused) : selectedId;
    const i = shown.findIndex((c) => c.id === from);
    const next = shown[e.key === "ArrowDown" ? Math.min(shown.length - 1, i + 1) : Math.max(0, i - 1)];
    if (!next) return;
    if (e.shiftKey) {
      if (anchor === null) anchor = from;
      range(next.id);
    } else {
      marked = [];
      anchor = next.id;
      selected = { kind: "item", id: next.id };
    }
    listEl?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
  }

  onMount(() => {
    void load();
    const un = api.onDavSync((e) => {
      const n = new Set(syncing);
      if (e.state === "running") n.add(e.accountId);
      else n.delete(e.accountId);
      syncing = n;
      if (e.state === "error" && e.message) error = e.message;
      if (e.state === "done") void load();
    });
    return () => void un.then((f) => f());
  });
</script>

<div class="contacts" style:--col-list={`${prefs.listWidth}px`}>
  <DavSidebar
    mode="contacts"
    kind="addressbook"
    {accounts}
    {collections}
    {syncing}
    {onmode}
    ontoggle={toggle}
    onsync={syncAll}
    onnew={() => (selected = { kind: "new" })}
    {onsettings}
    {onlock}
  />

  <section class="list" aria-label="Kontakte">
    <div class="head" data-tauri-drag-region>
      <div class="t">
        <h2>Kontakte</h2>
        <span>{contacts.length === 1 ? "1 Kontakt" : `${contacts.length} Kontakte`}</span>
      </div>
      <label class="search">
        <Icon name="search" size="s" />
        <span class="sr-only">Kontakte filtern</span>
        <input type="search" placeholder="Suchen" bind:value={filter} onkeydown={(e) => e.key === "Escape" && (filter = "")} />
      </label>
    </div>
    {#if error}<p class="error pad" role="alert">{error}</p>{/if}
    {#if notice}<p class="info pad" role="status">{notice}</p>{/if}
    {#if shown.length === 0}
      <p class="hint pad">{filter ? "Keine Treffer." : books.length ? "Keine Kontakte." : "Noch kein Adressbuch."}</p>
    {/if}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <ul class="rows" role="listbox" aria-label="Kontakte" aria-multiselectable="true" bind:this={listEl} onkeydown={key}>
      {#each groups as g (g.letter)}
        <li class="letter" role="presentation" aria-hidden="true">{g.letter}</li>
        {#each g.items as c (c.id)}
          {@const sel = isSel(c.id)}
          <li
            role="option"
            aria-selected={sel}
            tabindex={sel || (selectedId === null && c === shown[0]) ? 0 : -1}
            data-id={c.id}
            class="row"
            class:sel
            onclick={(e) => rowClick(e, c.id)}
            onkeydown={(e) => {
              if (e.key === " " && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                toggleMark(c.id);
              } else if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                marked = [];
                selected = { kind: "item", id: c.id };
              }
            }}
          >
            <input
              type="checkbox"
              class="pick"
              class:on={marked.length > 0}
              tabindex="-1"
              aria-hidden="true"
              checked={marked.includes(c.id)}
              onclick={(e) => {
                e.stopPropagation();
                toggleMark(c.id);
              }}
              data-testid="kontakt-auswahl"
            />
            <span class="av" aria-hidden="true">{initials(c.name)}</span>
            <span
              class="book"
              style:--cal-color={collectionColor(bookOf(c.collectionId))}
              title={bookOf(c.collectionId)?.name}
              aria-hidden="true"
              data-testid="kontakt-buchfarbe"
            ></span>
            <span class="txt">
              <span class="name">{c.name || "(ohne Namen)"}</span>
              {#if c.subtitle}<span class="sub">{c.subtitle}</span>{/if}
            </span>
            {#if c.conflict}<Icon name="warning" size="s" label="Konflikt" />{:else if c.pending}<Icon name="sync" size="s" label="Wartet auf den Server" />{/if}
          </li>
        {/each}
      {/each}
    </ul>
  </section>

  <Splitter
    value={prefs.listWidth}
    min={LIST_MIN}
    max={LIST_MAX}
    defaultValue={LIST_DEFAULT}
    onchange={(w, commit) => prefs.setListWidth(w, commit)}
  />

  {#if marked.length > 1}
    <section class="bulk" aria-label="Mehrere Kontakte" data-testid="kontakte-mehrfach">
      <Icon name="contacts" />
      <p><b>{marked.length} Kontakte ausgewählt</b></p>
      {#if confirmMany}
        <p class="warning" role="status">{marked.length} Kontakte wirklich löschen? Sie werden auch auf dem Server gelöscht.</p>
      {/if}
      <div class="bulkactions">
        <button type="button" class="danger" disabled={deleting} onclick={removeMany} data-testid="kontakte-loeschen">
          {deleting ? "Wird gelöscht …" : confirmMany ? `${marked.length} Kontakte löschen` : `${marked.length} löschen …`}
        </button>
        <button type="button" class="secondary" onclick={() => { marked = []; confirmMany = false; }}>Auswahl aufheben</button>
      </div>
    </section>
  {:else}
  <ContactPanel
    bind:this={panelRef}
    itemId={selected?.kind === "item" ? selected.id : null}
    creating={selected?.kind === "new"}
    {books}
    {oncompose}
    onnotice={(m) => (notice = m)}
    onchanged={(id) => {
      notice = "";
      selected = id === null ? null : { kind: "item", id };
      void load();
    }}
    oncancel={() => (selected = null)}
    ondeleted={(id) => {
      notice = "";
      const next = nextAfterRemoval(
        shown.map((c) => c.id),
        [id],
      );
      selected = null;
      void load().then(() => selectAfter(next));
    }}
  />
  {/if}
</div>

<style>
  .contacts {
    display: grid;
    grid-template-columns: var(--col-sidebar) var(--col-list) auto minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
    background: var(--bg-content);
  }
  .list {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .head {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 0 var(--sp-3) 0 var(--sp-4);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  .t {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  .t h2 {
    margin: 0;
    font-size: var(--fs-m);
  }
  .t span {
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    border-radius: var(--radius-pill);
    padding: 0 10px;
    background: var(--bg-subtle);
    color: var(--text-2);
    width: 150px;
    flex: none;
  }
  .search:focus-within {
    outline: 2px solid var(--focus);
  }
  .search input {
    all: unset;
    flex: 1;
    min-width: 0;
    font-size: var(--fs-s);
    color: var(--text);
  }
  .pad {
    padding: var(--sp-3) var(--sp-4);
    margin: 0;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: var(--sp-1) var(--sp-2);
    overflow-y: auto;
    flex: 1;
  }
  .letter {
    position: sticky;
    top: 0;
    padding: var(--sp-1) 10px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-2);
    background: var(--bg-content);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-height: 44px;
    padding: 4px 10px;
    border-radius: var(--radius-m);
    cursor: default;
  }
  .row:hover:not(.sel) {
    background: var(--bg-hover);
  }
  .row:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: -2px;
  }
  .row.sel {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .av {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: var(--fs-xs);
    font-weight: 600;
    background: var(--sel-inactive);
    color: var(--text);
  }
  .book {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  .sel .book {
    box-shadow: 0 0 0 1.5px var(--on-accent);
  }
  .sel .av {
    background: rgb(255 255 255 / 25%);
    color: var(--on-accent);
  }
  .txt {
    display: grid;
    min-width: 0;
    flex: 1;
  }
  .name {
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub {
    font-size: var(--fs-s);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sel .sub {
    color: inherit;
    opacity: 0.85;
  }
  .pick {
    width: 13px;
    height: 13px;
    min-height: 0;
    margin: 0 -4px 0 0;
    padding: 0;
    flex: none;
    opacity: 0;
    accent-color: var(--accent);
  }
  .row:hover .pick,
  .pick.on {
    opacity: 1;
  }
  .bulk {
    display: grid;
    justify-items: center;
    align-content: center;
    gap: var(--sp-3);
    padding: var(--sp-5);
    color: var(--text-2);
    text-align: center;
    background: var(--bg-content);
  }
  .bulk p {
    margin: 0;
  }
  .bulk b {
    color: var(--text);
  }
  .bulkactions {
    display: grid;
    gap: var(--sp-2);
    width: min(100%, var(--field-w));
  }
</style>
