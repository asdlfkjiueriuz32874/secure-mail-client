<script lang="ts">
  // Kontakte: Seitenleiste (Adressbücher je DAV-Konto) | Liste (A–Z, Filter)
  // | Zieh-Griff | Kontaktbereich. Raster und Breite wie bei Mail.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { initials } from "./format";
  import { prefs, LIST_DEFAULT, LIST_MAX, LIST_MIN } from "./prefs.svelte";
  import ContactPanel from "./ContactPanel.svelte";
  import DavSidebar from "./DavSidebar.svelte";
  import Icon from "./Icon.svelte";
  import type { Mode } from "./ModeSwitch.svelte";
  import Splitter from "./Splitter.svelte";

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

  function key(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = shown.findIndex((c) => c.id === selectedId);
    const next = shown[e.key === "ArrowDown" ? Math.min(shown.length - 1, i + 1) : Math.max(0, i - 1)];
    if (next) {
      selected = { kind: "item", id: next.id };
      listEl?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
    }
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
    <ul class="rows" role="listbox" aria-label="Kontakte" bind:this={listEl} onkeydown={key}>
      {#each groups as g (g.letter)}
        <li class="letter" role="presentation" aria-hidden="true">{g.letter}</li>
        {#each g.items as c (c.id)}
          {@const sel = c.id === selectedId}
          <li
            role="option"
            aria-selected={sel}
            tabindex={sel || (selectedId === null && c === shown[0]) ? 0 : -1}
            data-id={c.id}
            class="row"
            class:sel
            onclick={() => (selected = { kind: "item", id: c.id })}
            onkeydown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                selected = { kind: "item", id: c.id };
              }
            }}
          >
            <span class="av" aria-hidden="true">{initials(c.name)}</span>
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

  <ContactPanel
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
  />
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
</style>
