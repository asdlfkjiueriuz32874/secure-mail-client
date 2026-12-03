<script lang="ts">
  // Nachrichtenliste: Absender (fett bei ungelesen), Betreff, einzeilige
  // Vorschau, Datum rechtsbündig. Auswahl per Maus oder ↑/↓.
  // Verschlüsselte Nachrichten zeigen nie eine Vorschau aus dem Inhalt.
  import type * as api from "./api";
  import { listDate, listSubject, senderName } from "./format";
  import Icon from "./Icon.svelte";

  let {
    title,
    subtitle,
    messages,
    selectedId,
    readerCollapsed,
    onopen,
    ontogglereader,
    filter = $bindable(""),
  }: {
    title: string;
    subtitle: string;
    messages: api.MessageRow[];
    selectedId: number | null;
    readerCollapsed: boolean;
    onopen: (m: api.MessageRow) => void;
    ontogglereader: () => void;
    filter?: string;
  } = $props();

  const shown = $derived.by(() => {
    const f = filter.trim().toLowerCase();
    if (!f) return messages;
    return messages.filter(
      (m) => m.from.toLowerCase().includes(f) || m.subject.toLowerCase().includes(f) || m.preview.toLowerCase().includes(f),
    );
  });

  let listEl = $state<HTMLUListElement | null>(null);

  function key(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = shown.findIndex((m) => m.id === selectedId);
    const next = shown[e.key === "ArrowDown" ? Math.min(shown.length - 1, i + 1) : Math.max(0, i - 1)];
    if (next) {
      onopen(next);
      listEl?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
    }
  }

  const previewOf = (m: api.MessageRow) =>
    m.encrypted ? "Inhalt verschlüsselt – Vorschau erst nach dem Öffnen" : m.preview;
</script>

<section class="list" aria-label="Nachrichten">
  <div class="head" data-tauri-drag-region>
    <div class="t">
      <h2>{title}</h2>
      <span>{subtitle}</span>
    </div>
    <label class="search">
      <Icon name="search" size="s" />
      <span class="sr-only">Nachrichten filtern</span>
      <input type="search" placeholder="Suchen" bind:value={filter} />
    </label>
    {#if readerCollapsed}
      <button
        type="button"
        class="iconbtn"
        aria-pressed="false"
        aria-label="Lesebereich einblenden"
        title="Lesebereich einblenden (Strg/⌘ + Umschalt + M)"
        onclick={ontogglereader}
        data-testid="lesebereich-umschalten"
      >
        <Icon name="pane" />
      </button>
    {/if}
  </div>

  {#if shown.length === 0}
    <p class="hint empty">{filter ? "Keine Treffer in diesem Ordner." : "Keine Nachrichten in diesem Ordner."}</p>
  {/if}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <ul class="rows" role="listbox" aria-label={title} bind:this={listEl} onkeydown={key}>
    {#each shown as m (m.id)}
      {@const sel = m.id === selectedId}
      <li
        role="option"
        aria-selected={sel}
        tabindex={sel || (selectedId === null && m === shown[0]) ? 0 : -1}
        data-id={m.id}
        class="row"
        class:sel
        class:unread={!m.seen}
        onclick={() => onopen(m)}
        onkeydown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onopen(m);
          }
        }}
      >
        {#if !m.seen}<span class="dot" aria-label="ungelesen"></span>{/if}
        {#if m.flagged}<span class="flag" title="Markiert"><Icon name="flag" size="s" label="markiert" /></span>{/if}
        <span class="from">{senderName(m.from)}</span>
        <span class="date">{listDate(m.date)}</span>
        <span class="subj">
          {#if m.encrypted}<Icon name="lock" size="s" label="verschlüsselt" />{/if}
          {#if m.hasAttachments}<Icon name="clip" size="s" label="Anhang" />{/if}
          <span class="subj-text">{listSubject(m.subject)}</span>
        </span>
        <span class="prev">{previewOf(m)}</span>
      </li>
    {/each}
  </ul>
</section>

<style>
  .list {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-content);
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
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .t span {
    font-size: var(--fs-xs);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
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
  .search input::placeholder {
    color: var(--text-2);
  }
  .empty {
    padding: var(--sp-4);
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: var(--sp-1) var(--sp-2);
    overflow-y: auto;
    flex: 1;
  }
  .row {
    position: relative;
    min-height: var(--row-list);
    padding: 10px 10px 10px 22px;
    border-radius: var(--radius-m);
    display: grid;
    grid-template-columns: 1fr auto;
    column-gap: var(--sp-2);
    line-height: 1.35;
    cursor: default;
  }
  .row + .row::before {
    content: "";
    position: absolute;
    top: 0;
    left: 22px;
    right: 10px;
    border-top: 1px solid var(--line);
  }
  .row.sel::before,
  .row.sel + .row::before {
    display: none;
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
  .from {
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .unread .from {
    font-weight: 700;
  }
  .date {
    font-size: var(--fs-s);
    color: var(--text-2);
    text-align: right;
    white-space: nowrap;
  }
  .subj {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-s);
    min-width: 0;
  }
  .subj-text {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .prev {
    grid-column: 1 / -1;
    font-size: var(--fs-s);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sel .date,
  .sel .prev {
    color: inherit;
    opacity: 0.85;
  }
  .dot {
    position: absolute;
    left: 8px;
    top: 16px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
  }
  .sel .dot {
    background: var(--on-accent);
  }
  .flag {
    position: absolute;
    left: 6px;
    top: 34px;
    color: var(--flag);
    display: flex;
  }
  .sel .flag {
    color: var(--on-accent);
  }
</style>
