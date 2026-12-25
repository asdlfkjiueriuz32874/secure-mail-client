<script lang="ts">
  // Nachrichtenliste: Absender (fett bei ungelesen), Betreff, einzeilige
  // Vorschau, Datum rechtsbündig. Auswahl per Maus oder ↑/↓.
  // Verschlüsselte Nachrichten zeigen nie eine Vorschau aus dem Inhalt.
  // Mit Suchbegriff zeigt die Liste Treffer der lokalen Suche (Mailbox
  // führt die Suche aus) mit Fundort und Ausschnitt.
  import type * as api from "./api";
  import { labelName, listDate, listSubject, nextAfterRemoval, senderName, snippetParts } from "./format";
  import { tick, untrack, type Snippet } from "svelte";
  import Icon from "./Icon.svelte";
  import Loading from "./Loading.svelte";
  import { labelColor } from "./davcolors";
  import { DRAG_THRESHOLD, dropTargetAt, msgDrag, resetDrag } from "./messageDrag.svelte";

  export type ListRow = api.MessageRow & { place?: string; snippet?: string };
  export type SearchScope = "folder" | "account" | "all";

  let {
    title,
    subtitle,
    messages,
    selectedId,
    readerCollapsed,
    onopen,
    ontogglereader,
    query = $bindable(""),
    scope = $bindable<SearchScope>("folder"),
    searching = false,
    pending = 0,
    searchError = "",
    serverTarget = null,
    serverInfo = null,
    onserversearch,
    labels = [],
    body,
    marked = $bindable<number[]>([]),
    ondelete,
    ondropto,
    onseen,
    onflag,
    onedit,
    moveTargetsFor,
    onmove,
    threads = null,
    expandAll = false,
    hasMore = false,
    loadingMore = false,
    loading = false,
    onloadmore,
    filterbar,
    accent,
  }: {
    title: string;
    subtitle: string;
    messages: ListRow[];
    selectedId: number | null;
    readerCollapsed: boolean;
    onopen: (m: ListRow) => void;
    ontogglereader: () => void;
    query?: string;
    scope?: SearchScope;
    searching?: boolean;
    pending?: number;
    searchError?: string;
    /** Konto · Ordner, in dem die Server-Suche suchen würde. */
    serverTarget?: string | null;
    /** Gesetzt, wenn die Treffer von der Server-Suche stammen. */
    serverInfo?: string | null;
    onserversearch?: () => void;
    /** Bekannte Labels (Namen zu Schlüsselwörtern). */
    labels?: api.Label[];
    /** Statt der Nachrichten eigener Inhalt (Postausgang, lokale Entwürfe);
     *  dann ohne Suche. */
    body?: Snippet;
    /** Mehrfachauswahl (IDs); leer = nur die geöffnete Nachricht. */
    marked?: number[];
    /** Entf/Rücktaste: Auswahl löschen. */
    ondelete?: (ids: number[]) => void;
    /** Nachrichten auf einen Ordner der Seitenleiste gezogen. */
    ondropto?: (accountId: string, folderId: number, ids: number[]) => void;
    /** Kontextmenü: Nachrichten als gelesen (`true`) bzw. ungelesen markieren. */
    onseen?: (ids: number[], seen: boolean) => void;
    /** Kontextmenü: Nachrichten markieren (`true`) bzw. Markierung entfernen (#169). */
    onflag?: (ids: number[], flagged: boolean) => void;
    /** #193: Entwurfsordner: Entwurf bearbeiten (Doppelklick, Kontextmenü). */
    onedit?: (id: number) => void;
    /** #192: Zielordner für das Kontextmenü (bzw. warum es keine gibt). */
    moveTargetsFor?: (ids: number[]) => { targets: { id: number; label: string }[]; hint: string };
    /** #192: Kontextmenü: Nachrichten in den Ordner verschieben. */
    onmove?: (ids: number[], target: number) => void;
    /** Konversationsansicht: Nachricht → Wurzel (`null` = Einzelnachrichten). */
    threads?: Map<number, number> | null;
    /** Leiste über der Liste (z. B. Filterchips im gemeinsamen Posteingang). */
    filterbar?: Snippet;
    /** Kontofarbe einer Zeile (gemeinsamer Posteingang, Feature 39). */
    accent?: (m: ListRow) => { color: string; name: string } | null;
    /** Konversationen anfangs aufgeklappt (Einstellung, #136). */
    expandAll?: boolean;
    /** Nachladen (#148): Es gibt weitere Nachrichten. */
    hasMore?: boolean;
    loadingMore?: boolean;
    /** #197: Liste der gewählten Ansicht wird geladen. */
    loading?: boolean;
    onloadmore?: () => void;
  } = $props();

  // Nachladen (#148): kurz vor dem Ende der Liste (oder per Pfeil nach
  // unten auf der letzten Zeile) weitere Nachrichten anfordern.
  const MORE_MARGIN = 400;
  function moreIfNeeded(force: boolean) {
    if (!hasMore || loadingMore || !onloadmore) return;
    const el = listEl;
    if (force || (el && el.scrollTop + el.clientHeight >= el.scrollHeight - MORE_MARGIN)) onloadmore();
  }

  // Ziehen auf einen Ordner (Pointer-Ereignisse, siehe messageDrag.svelte.ts).
  // Unter der Schwelle bleibt es ein Klick. Ist die gezogene Zeile Teil der
  // Mehrfachauswahl, werden alle markierten Nachrichten gezogen.
  let press: { id: number; x: number; y: number } | null = null;
  let swallowClick = false;
  const canDrag = $derived(!!ondropto && query.trim() === "" && !body);

  function pressRow(e: PointerEvent, m: ListRow) {
    if (!canDrag || e.button !== 0 || (e.target as HTMLElement).closest("input")) return;
    press = { id: m.id, x: e.clientX, y: e.clientY };
    // Kein Markieren von Text, solange die Taste gedrückt ist.
    document.addEventListener("selectstart", noSelect);
    window.addEventListener("pointermove", movePress);
    window.addEventListener("pointerup", releasePress);
    window.addEventListener("pointercancel", cancelPress);
    window.addEventListener("keydown", escPress, true);
  }

  function movePress(e: PointerEvent) {
    if (!press) return;
    if (!msgDrag.active) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < DRAG_THRESHOLD) return;
      const ids = marked.length > 1 && marked.includes(press.id) ? [...marked] : [press.id];
      const first = messages.find((m) => m.id === press!.id);
      msgDrag.ids = ids;
      msgDrag.label = ids.length > 1 ? `${ids.length} Nachrichten` : listSubject(first?.subject ?? "");
      msgDrag.active = true;
      window.getSelection()?.removeAllRanges();
      // Hand-Zeiger und keine Auswahl im ganzen Fenster (app.css).
      document.documentElement.classList.add("msg-dragging");
    }
    msgDrag.x = e.clientX;
    msgDrag.y = e.clientY;
    msgDrag.over = dropTargetAt(e.clientX, e.clientY);
  }

  function releasePress(e: PointerEvent) {
    if (msgDrag.active) {
      const target = dropTargetAt(e.clientX, e.clientY);
      const ids = msgDrag.ids;
      // Der folgende Klick gehört zum Ziehen, nicht zur Zeile.
      swallowClick = true;
      setTimeout(() => (swallowClick = false), 0);
      if (target) ondropto?.(target.accountId, target.folderId, ids);
    }
    cancelPress();
  }

  function escPress(e: KeyboardEvent) {
    if (e.key === "Escape" && msgDrag.active) {
      e.preventDefault();
      e.stopPropagation();
      cancelPress();
    }
  }

  function noSelect(e: Event) {
    e.preventDefault();
  }

  function cancelPress() {
    press = null;
    resetDrag();
    document.removeEventListener("selectstart", noSelect);
    document.documentElement.classList.remove("msg-dragging");
    window.removeEventListener("pointermove", movePress);
    window.removeEventListener("pointerup", releasePress);
    window.removeEventListener("pointercancel", cancelPress);
    window.removeEventListener("keydown", escPress, true);
  }

  $effect(() => cancelPress);

  // Mehrfachauswahl nur in der Ordneransicht (nicht in Suchtreffern).
  const multi = $derived(query.trim() === "" && !body);

  // Konversationsansicht (Feature 33): Gruppen in der Reihenfolge ihrer
  // jüngsten Nachricht; oben die Wurzel (bzw. die älteste geladene),
  // darunter die übrigen chronologisch, eingeklappt.
  type Group = { root: number; head: ListRow; rest: ListRow[]; unread: number };
  type RowInfo = { group: Group; head: boolean };
  const conv = $derived(!!threads && multi);
  // Per Hand umgeschaltete Konversationen (Abweichung von `expandAll`).
  let flipped = $state<number[]>([]);
  const isOpen = (root: number) => expandAll !== flipped.includes(root);
  // Neue Grundeinstellung: Handänderungen verwerfen.
  $effect(() => {
    void expandAll;
    untrack(() => (flipped = []));
  });
  const groups = $derived.by((): Group[] | null => {
    if (!conv || !threads) return null;
    const by = new Map<number, ListRow[]>();
    const order: number[] = [];
    for (const m of messages) {
      const r = threads.get(m.id) ?? m.id;
      let g = by.get(r);
      if (!g) {
        g = [];
        by.set(r, g);
        order.push(r);
      }
      g.push(m);
    }
    return order.map((r) => {
      const g = by.get(r)!;
      const sorted = [...g].sort((a, b) => (a.date ?? 0) - (b.date ?? 0) || a.id - b.id);
      const head = g.find((m) => m.id === r) ?? sorted[0]!;
      return { root: r, head, rest: sorted.filter((m) => m !== head), unread: g.filter((m) => !m.seen).length };
    });
  });
  const rowInfo = $derived.by(() => {
    const map = new Map<number, RowInfo>();
    for (const g of groups ?? []) {
      map.set(g.head.id, { group: g, head: true });
      for (const m of g.rest) map.set(m.id, { group: g, head: false });
    }
    return map;
  });
  /** Sichtbare Zeilen (eingeklappte Antworten ausgeblendet). */
  const visible = $derived.by((): ListRow[] => {
    if (!groups) return messages;
    const out: ListRow[] = [];
    for (const g of groups) {
      out.push(g.head);
      if (isOpen(g.root)) out.push(...g.rest);
    }
    return out;
  });

  function setExpanded(root: number, open: boolean) {
    if (open === isOpen(root)) return;
    flipped = flipped.includes(root) ? flipped.filter((r) => r !== root) : [...flipped, root];
  }

  // Neu geöffnete Antwort in einer eingeklappten Konversation: aufklappen
  // (nur beim Wechsel der Nachricht bzw. der Gruppierung, damit Zuklappen
  // per Hand wirkt).
  $effect(() => {
    const id = selectedId;
    void threads;
    untrack(() => {
      const info = id === null ? undefined : rowInfo.get(id);
      if (info && !info.head) setExpanded(info.group.root, true);
    });
  });
  let anchor = $state<number | null>(null);
  const isSel = (id: number) => (marked.length > 0 ? marked.includes(id) : id === selectedId);

  function toggle(id: number) {
    const base = marked.length === 0 && selectedId !== null ? [selectedId] : marked;
    marked = base.includes(id) ? base.filter((x) => x !== id) : [...base, id];
    anchor = id;
  }

  function range(to: number) {
    const from = anchor ?? selectedId ?? to;
    const a = visible.findIndex((m) => m.id === from);
    const b = visible.findIndex((m) => m.id === to);
    if (a < 0 || b < 0) return;
    marked = visible.slice(Math.min(a, b), Math.max(a, b) + 1).map((m) => m.id);
  }

  function rowClick(e: MouseEvent, m: ListRow) {
    if (multi && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      toggle(m.id);
    } else if (multi && e.shiftKey) {
      e.preventDefault();
      range(m.id);
    } else {
      marked = [];
      anchor = m.id;
      onopen(m);
    }
  }

  function rowKey(e: KeyboardEvent, m: ListRow) {
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      openMenu(m, r.left + 24, r.top + r.height / 2, e.currentTarget as HTMLElement);
    } else if (multi && e.key === " " && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      toggle(m.id);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      marked = [];
      onopen(m);
    }
  }

  /** Auswahl, auf die Entf und die Sammelaktionen wirken. */
  const current = () => (marked.length > 0 ? marked : selectedId !== null ? [selectedId] : []);

  // Kontextmenü (Rechtsklick, Kontextmenü-Taste, Umschalt+F10): wirkt auf
  // die Mehrfachauswahl, wenn die Zeile dazugehört, sonst auf die Zeile.
  let menu = $state<{ x: number; y: number; ids: number[]; from: HTMLElement | null } | null>(null);
  let menuEl = $state<HTMLDivElement | null>(null);
  const menuRows = $derived(menu ? messages.filter((m) => menu!.ids.includes(m.id)) : []);
  const anyUnread = $derived(menuRows.some((m) => !m.seen));
  const anyRead = $derived(menuRows.some((m) => m.seen));
  const anyUnflagged = $derived(menuRows.some((m) => !m.flagged));
  const anyFlagged = $derived(menuRows.some((m) => m.flagged));
  const hasMenu = $derived(!!(onseen || onflag || ondelete || onedit || onmove));

  // #192: Untermenü „In Ordner verschieben“.
  const SUB_WIDTH = 240;
  let submenu = $state<{ x: number; y: number } | null>(null);
  let subEl = $state<HTMLDivElement | null>(null);
  let moveItem = $state<HTMLButtonElement | null>(null);
  const searching_ = $derived(query.trim() !== "");
  const move = $derived(menu && onmove && moveTargetsFor && !searching_ ? moveTargetsFor(menu.ids) : null);
  const canMove = $derived(!!move && move.targets.length > 0);
  // Ohne Ziel und ohne Grund (Konto mit nur einem Ordner) entfällt der Eintrag.
  const showMove = $derived(!!onmove && (searching_ || canMove || !!move?.hint));

  async function openSub(focus: boolean) {
    if (!canMove || !menuEl || !moveItem) return;
    if (!submenu) {
      const outer = menuEl.getBoundingClientRect();
      const top = moveItem.getBoundingClientRect().top;
      const x = outer.right + SUB_WIDTH <= window.innerWidth ? outer.right : Math.max(0, outer.left - SUB_WIDTH);
      submenu = { x, y: top };
      await tick();
      if (!submenu || !subEl) return;
      // Innerhalb des Fensters halten; lange Listen scrollen im Untermenü.
      submenu.y = Math.max(8, Math.min(top, window.innerHeight - subEl.offsetHeight - 8));
    }
    if (focus) subEl?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
  }

  function closeSub(refocus: boolean) {
    submenu = null;
    if (refocus) moveItem?.focus();
  }

  function chooseTarget(target: number) {
    const ids = menu?.ids ?? [];
    closeMenu();
    if (ids.length > 0) onmove?.(ids, target);
  }
  const canEdit = $derived(!!onedit && query.trim() === "" && !body);

  function rowDblClick(e: MouseEvent, m: ListRow) {
    if (!canEdit || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if ((e.target as HTMLElement).closest("input, button")) return;
    onedit?.(m.id);
  }

  function chooseEdit() {
    const id = menu?.ids[0];
    closeMenu();
    if (id !== undefined) onedit?.(id);
  }

  function openMenu(m: ListRow, x: number, y: number, from: HTMLElement | null) {
    if (!hasMenu) return;
    const ids = marked.length > 0 && marked.includes(m.id) ? [...marked] : [m.id];
    menu = { x, y, ids, from };
    submenu = null;
    void tick().then(() => menuEl?.querySelector<HTMLElement>('[role="menuitem"]')?.focus());
  }

  function rowMenu(e: MouseEvent, m: ListRow) {
    if (!hasMenu) return;
    e.preventDefault();
    openMenu(m, e.clientX, e.clientY, e.currentTarget as HTMLElement);
  }

  function closeMenu(refocus = true) {
    const from = menu?.from;
    menu = null;
    submenu = null;
    if (refocus) from?.focus();
  }

  function choose(seen: boolean) {
    const ids = menu?.ids ?? [];
    closeMenu();
    if (ids.length > 0) onseen?.(ids, seen);
  }

  function chooseFlag(flagged: boolean) {
    const ids = menu?.ids ?? [];
    closeMenu();
    if (ids.length > 0) onflag?.(ids, flagged);
  }

  function chooseDelete() {
    const ids = menu?.ids ?? [];
    closeMenu();
    if (ids.length > 0) ondelete?.(ids);
  }

  function menuKey(e: KeyboardEvent) {
    const active = document.activeElement as HTMLElement;
    const inSub = !!subEl?.contains(active);
    const root = inSub ? subEl : menuEl;
    const items = [...(root?.querySelectorAll<HTMLElement>(':scope > [role="menuitem"]') ?? [])];
    const i = items.indexOf(active);
    if (inSub && (e.key === "Escape" || e.key === "ArrowLeft")) {
      e.preventDefault();
      closeSub(true);
    } else if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      closeMenu();
    } else if (active === moveItem && (e.key === "ArrowRight" || e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      void openSub(true);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = items.length;
      items[(i + (e.key === "ArrowDown" ? 1 : n - 1) + n) % n]?.focus();
      if (!inSub) submenu = null;
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      items[e.key === "Home" ? 0 : items.length - 1]?.focus();
      if (!inSub) submenu = null;
    }
  }

  function outside(e: PointerEvent) {
    if (menu && menuEl && !menuEl.contains(e.target as Node)) closeMenu(false);
  }

  const inSearch = $derived(query.trim() !== "");
  const scopes: { id: SearchScope; label: string }[] = [
    { id: "folder", label: "Dieser Ordner" },
    { id: "account", label: "Dieses Konto" },
    { id: "all", label: "Alle Konten" },
  ];

  let listEl = $state<HTMLUListElement | null>(null);
  let searchEl = $state<HTMLInputElement | null>(null);

  /** Feature 46: Nachricht, die nach dem Entfernen von `ids` gewählt wird
   *  (in Anzeigereihenfolge, auch bei Konversationen). */
  export function nextAfter(ids: number[]): number | null {
    return nextAfterRemoval(
      visible.map((m) => m.id),
      ids,
    );
  }

  /** Fokus zurück in die Liste (gewählte oder erste Nachricht). Auch von
   *  außen nutzbar, z. B. nach dem Senden. */
  export function focusList() {
    const el =
      listEl?.querySelector<HTMLElement>('[role="option"][aria-selected="true"], [role="treeitem"][aria-selected="true"]') ??
      listEl?.querySelector<HTMLElement>('[role="option"], [role="treeitem"]');
    if (el) el.focus();
    else searchEl?.blur();
  }

  // Strg/⌘ + F: Suchfeld.
  function globalKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      searchEl?.focus();
      searchEl?.select();
    }
  }

  function key(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (multi && mod && !e.shiftKey && e.key.toLowerCase() === "a") {
      e.preventDefault();
      marked = messages.map((m) => m.id);
      return;
    }
    if (e.key === "Escape" && marked.length > 0) {
      e.preventDefault();
      marked = [];
      return;
    }
    if ((e.key === "Delete" || e.key === "Backspace") && !e.altKey && !mod && ondelete) {
      const ids = current();
      if (ids.length > 0) {
        e.preventDefault();
        ondelete(ids);
      }
      return;
    }
    if (conv && (e.key === "ArrowRight" || e.key === "ArrowLeft") && !mod && !e.shiftKey && !e.altKey) {
      // Konversation auf-/zuklappen; ← auf einer Antwort: zur ersten Nachricht.
      const fid = Number((document.activeElement as HTMLElement | null)?.dataset?.id ?? selectedId);
      const info = rowInfo.get(fid);
      if (!info) return;
      e.preventDefault();
      const g = info.group;
      if (e.key === "ArrowRight") {
        if (info.head && g.rest.length > 0) setExpanded(g.root, true);
      } else if (info.head) {
        setExpanded(g.root, false);
      } else {
        marked = [];
        anchor = g.head.id;
        onopen(g.head);
        void tick().then(() => listEl?.querySelector<HTMLElement>(`[data-id="${g.head.id}"]`)?.focus());
      }
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const focused = (document.activeElement as HTMLElement | null)?.dataset?.id;
    const from = multi && e.shiftKey && focused ? Number(focused) : selectedId;
    const i = visible.findIndex((m) => m.id === from);
    // Letzte Zeile erreicht: weitere nachladen (#148).
    if (e.key === "ArrowDown" && i >= visible.length - 1) moreIfNeeded(true);
    const next = visible[e.key === "ArrowDown" ? Math.min(visible.length - 1, i + 1) : Math.max(0, i - 1)];
    if (!next) return;
    if (multi && e.shiftKey) {
      // Bereich erweitern, ohne zu öffnen.
      if (anchor === null) anchor = from;
      range(next.id);
    } else {
      marked = [];
      anchor = next.id;
      onopen(next);
    }
    listEl?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
  }

  function searchKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      query = "";
      void tick().then(focusList);
    } else if (e.key === "ArrowDown" && messages.length > 0) {
      e.preventDefault();
      listEl?.querySelector<HTMLElement>('[role="option"], [role="treeitem"]')?.focus();
    }
  }

  function scopeKey(e: KeyboardEvent) {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const i = scopes.findIndex((s) => s.id === scope);
    const n = scopes[(i + (e.key === "ArrowRight" ? 1 : scopes.length - 1)) % scopes.length];
    if (!n) return;
    scope = n.id;
    (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-scope="${n.id}"]`)?.focus();
  }

  const previewOf = (m: ListRow) =>
    m.encrypted
      ? inSearch
        ? "Inhalt verschlüsselt – nur Absender und Empfänger durchsucht"
        : "Inhalt verschlüsselt – Vorschau erst nach dem Öffnen"
      : m.preview;

  const emptyText = $derived(
    inSearch
      ? searching
        ? "Suche läuft …"
        : "Keine Treffer."
      : "Keine Nachrichten in diesem Ordner.",
  );
</script>

<svelte:window
  onkeydown={globalKey}
  onpointerdown={outside}
  onblur={() => menu && closeMenu(false)}
  onresize={() => menu && closeMenu(false)}
/>

<section class="list" aria-label="Nachrichten">
  <div class="head" data-tauri-drag-region>
    <div class="t">
      <h2>{title}</h2>
      <span>{subtitle}</span>
    </div>
    {#if !body}<div class="search" role="search" aria-label="Nachrichten durchsuchen">
      <Icon name="search" size="s" />
      <label class="sr-only" for="nachrichten-suche">Nachrichten durchsuchen</label>
      <input
        id="nachrichten-suche"
        type="search"
        placeholder="Suchen"
        title="Suchen (Strg/⌘ + F)"
        bind:value={query}
        bind:this={searchEl}
        onkeydown={searchKey}
        aria-describedby={inSearch ? "suchfilter-hilfe" : undefined}
        data-testid="suche"
      />
    </div>{/if}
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

  {#if body}
    <div class="special">{@render body()}</div>
  {:else}
  {#if filterbar && !inSearch}{@render filterbar()}{/if}
  {#if inSearch}
    <div class="searchbar">
      <div class="seg" role="radiogroup" aria-label="Suchbereich" tabindex="-1" onkeydown={scopeKey}>
        {#each scopes as s (s.id)}
          <button
            type="button"
            role="radio"
            aria-checked={scope === s.id}
            tabindex={scope === s.id ? 0 : -1}
            data-scope={s.id}
            onclick={() => (scope = s.id)}>{s.label}</button
          >
        {/each}
      </div>
      <p class="status" role="status">
        {#if searchError}
          <span class="err">{searchError}</span>
        {:else if !searching}
          {messages.length === 1 ? "1 Treffer" : `${messages.length} Treffer`}{#if messages.length >= 200}&nbsp;(die neuesten 200){/if}
        {/if}
        {#if serverInfo && !searchError && !searching}
          <span class="pend" data-testid="server-ergebnis">· vom Server, in {serverInfo}</span>
        {/if}
        {#if pending > 0}
          <span class="pend">· Suchindex wird aufgebaut, noch {pending} Nachrichten – Treffer können fehlen.</span>
        {/if}
      </p>
      <p class="filters" id="suchfilter-hilfe">
        Filter: <code>from:</code> <code>to:</code> <code>subject:</code> <code>label:</code> <code>has:attachment</code>
        <code>is:unread</code> <code>is:flagged</code> <code>after:JJJJ-MM-TT</code> <code>before:JJJJ-MM-TT</code>
      </p>
      {#if serverTarget && onserversearch && !serverInfo}
        <div class="server">
          <button type="button" class="small secondary" disabled={searching} onclick={onserversearch} data-testid="server-suche">
            Auf dem Server suchen in {serverTarget}
          </button>
          <span class="hint">Die Suchbegriffe gehen an den Server dieses Kontos.</span>
        </div>
      {/if}
    </div>
  {/if}

  {#if loading && !inSearch}
    <Loading text="Nachrichten werden geladen …" testid="liste-laedt" />
  {:else if messages.length === 0}
    <p class="hint empty">{emptyText}</p>
  {/if}
  {#snippet rowBody(m: ListRow, ci: RowInfo | undefined)}
    {@const many = !!ci && ci.head && ci.group.rest.length > 0}
    {@const acc = accent?.(m) ?? null}
    {#if acc}<span class="sr-only" data-testid="zeile-konto">Konto {acc.name}</span>{/if}
    {@const open = !!ci && isOpen(ci.group.root)}
        {#if multi}
          <!-- Mausbedienung; Tastatur: Strg/⌘+Leertaste, Umschalt+Pfeil -->
          <input
            type="checkbox"
            class="pick"
            tabindex="-1"
            aria-hidden="true"
            checked={marked.includes(m.id)}
            onclick={(e) => {
              e.stopPropagation();
              toggle(m.id);
            }}
            data-testid="auswahl"
          />
        {/if}
        {#if !m.seen}<span class="dot" aria-label="ungelesen"></span>{/if}
        {#if many}
          <!-- Mausbedienung; Tastatur: → aufklappen, ← zuklappen -->
          <button
            type="button"
            class="twisty"
            class:open
            tabindex="-1"
            aria-hidden="true"
            title={open ? "Konversation zuklappen" : "Konversation aufklappen"}
            onpointerdown={(e) => e.stopPropagation()}
            onclick={(e) => {
              e.stopPropagation();
              setExpanded(ci!.group.root, !open);
            }}
            data-testid="konversation-klappen"><Icon name="chevron" size="s" /></button
          >
        {/if}
        {#if m.flagged}<span class="flag" title="Markiert"><Icon name="flag" size="s" label="markiert" /></span>{/if}
        <span class="from">{#if m.answered}<span class="mark" title="Beantwortet" data-testid="beantwortet"><Icon name="reply" size="s" label="beantwortet" /></span>{/if}{#if m.forwarded}<span class="mark" title="Weitergeleitet" data-testid="weitergeleitet"><Icon name="forward" size="s" label="weitergeleitet" /></span>{/if}<span class="from-text">{senderName(m.from)}</span>{#if many}<span class="count" data-testid="konversation-anzahl">{ci!.group.rest.length + 1}<span class="sr-only"> Nachrichten in der Konversation{ci!.group.unread > 0 ? `, ${ci!.group.unread} ungelesen` : ""}</span></span>{/if}</span>
        <span class="date">{listDate(m.date)}</span>
        <span class="subj">
          {#if m.encrypted}<Icon name="lock" size="s" label="verschlüsselt" />{/if}
          {#if m.hasAttachments}<Icon name="clip" size="s" label="Anhang" />{/if}
          <span class="subj-text">{listSubject(m.subject)}</span>
        </span>
        {#if m.labels?.length}
          <span class="labels">
            {#each m.labels as k (k)}
              {@const lc = labelColor(labels.find((l) => l.keyword === k))}
              <span class="lab" data-testid="label-pille">{#if lc}<span class="ldot" style:--cal-color={lc} aria-hidden="true"></span>{/if}{labelName(k, labels)}</span>
            {/each}
          </span>
        {/if}
        {#if m.place}<span class="place"><Icon name="folder" size="s" />{m.place}</span>{/if}
        {#if m.snippet}
          <span class="prev snip">
            {#each snippetParts(m.snippet) as p, i (i)}{#if p.hit}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}
          </span>
        {:else}
          <span class="prev">{previewOf(m)}</span>
        {/if}
  {/snippet}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <ul class="rows" class:picking={marked.length > 0} role={conv ? "tree" : "listbox"} aria-label={title} aria-multiselectable={multi ? "true" : undefined} aria-busy={loading && !inSearch ? "true" : undefined} bind:this={listEl} onkeydown={key} onscroll={() => moreIfNeeded(false)} data-testid={conv ? "konversationsliste" : undefined}>
    {#each visible as m (m.id)}
      {@const sel = isSel(m.id)}
      {@const ci = conv ? rowInfo.get(m.id) : undefined}
      {#if ci}
        {@const many = ci.head && ci.group.rest.length > 0}
        <li
          role="treeitem"
          aria-selected={sel}
          aria-level={ci.head ? 1 : 2}
          aria-expanded={many ? isOpen(ci.group.root) : undefined}
          tabindex={sel || (selectedId === null && m === visible[0]) ? 0 : -1}
          data-id={m.id}
          style:--acc={accent?.(m)?.color}
          class="row"
          class:acct={!!accent?.(m)}
          class:child={!ci.head}
          class:sel
          class:unread={!m.seen}
          class:flagged={m.flagged}
          class:dragged={msgDrag.active && msgDrag.ids.includes(m.id)}
          onpointerdown={(e) => pressRow(e, m)}
          onclick={(e) => {
            if (!swallowClick) rowClick(e, m);
          }}
          ondblclick={(e) => rowDblClick(e, m)}
          oncontextmenu={(e) => rowMenu(e, m)}
          onkeydown={(e) => rowKey(e, m)}
        >
          {@render rowBody(m, ci)}
        </li>
      {:else}
        <li
          role="option"
          aria-selected={sel}
          tabindex={sel || (selectedId === null && m === visible[0]) ? 0 : -1}
          data-id={m.id}
          style:--acc={accent?.(m)?.color}
          class="row"
          class:acct={!!accent?.(m)}
          class:sel
          class:unread={!m.seen}
          class:flagged={m.flagged}
          class:dragged={msgDrag.active && msgDrag.ids.includes(m.id)}
          onpointerdown={(e) => pressRow(e, m)}
          onclick={(e) => {
            if (!swallowClick) rowClick(e, m);
          }}
          ondblclick={(e) => rowDblClick(e, m)}
          oncontextmenu={(e) => rowMenu(e, m)}
          onkeydown={(e) => rowKey(e, m)}
        >
          {@render rowBody(m, undefined)}
        </li>
      {/if}
    {/each}
  </ul>
  {#if hasMore || loadingMore}
    <div class="more" data-testid="weitere-laden">
      <span class="sr-only" aria-live="polite">{loadingMore ? "Weitere Nachrichten werden geladen" : ""}</span>
      {#if loadingMore}
        <span class="hint" aria-hidden="true">Wird geladen …</span>
      {:else}
        <button type="button" class="small secondary" onclick={() => onloadmore?.()}>Weitere Nachrichten laden</button>
      {/if}
    </div>
  {/if}
  {/if}
  {#if menu}
    <div
      class="ctxmenu"
      role="menu"
      tabindex="-1"
      aria-label={menu.ids.length > 1 ? `${menu.ids.length} Nachrichten` : "Nachricht"}
      style:left="{Math.min(menu.x, (typeof window === "undefined" ? 9999 : window.innerWidth) - 240)}px"
      style:top="{Math.min(menu.y, (typeof window === "undefined" ? 9999 : window.innerHeight) - (onmove ? 250 : 190))}px"
      bind:this={menuEl}
      onkeydown={menuKey}
      data-testid="kontextmenue"
    >
      {#if canEdit && menu.ids.length === 1}
        <button type="button" role="menuitem" tabindex="-1" onclick={chooseEdit} data-testid="ctx-entwurf-bearbeiten">
          <Icon name="compose" size="s" />Entwurf bearbeiten
        </button>
      {/if}
      {#if anyUnread && onseen}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => choose(true)} data-testid="ctx-gelesen">
          <Icon name="unread" size="s" />Als gelesen markieren{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
        </button>
      {/if}
      {#if anyRead && onseen}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => choose(false)} data-testid="ctx-ungelesen">
          <Icon name="unread" size="s" />Als ungelesen markieren{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
        </button>
      {/if}
      {#if onflag && anyUnflagged}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => chooseFlag(true)} data-testid="ctx-markieren">
          <Icon name="flag" size="s" />Markieren{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
        </button>
      {/if}
      {#if onflag && anyFlagged}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => chooseFlag(false)} data-testid="ctx-markierung-entfernen">
          <Icon name="flag" size="s" />Markierung entfernen{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
        </button>
      {/if}
      {#if showMove && menu}
        <button
          type="button"
          role="menuitem"
          tabindex="-1"
          bind:this={moveItem}
          aria-haspopup="menu"
          aria-expanded={!!submenu}
          aria-disabled={!canMove}
          onclick={() => void openSub(true)}
          onpointerenter={() => void openSub(false)}
          data-testid="ctx-verschieben"
        >
          <Icon name="folder" size="s" />In Ordner verschieben{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
          <span class="ctxmore">{#if searching_}folgt{:else}<Icon name="chevronRight" size="s" />{/if}</span>
        </button>
        {#if move?.hint}
          <p class="ctxhint" data-testid="ctx-verschieben-hinweis">{move.hint}</p>
        {/if}
        {#if submenu && move}
          <div
            class="ctxmenu submenu"
            role="menu"
            tabindex="-1"
            aria-label="Zielordner"
            style:left="{submenu.x}px"
            style:top="{submenu.y}px"
            bind:this={subEl}
            data-testid="ctx-zielordner"
          >
            {#each move.targets as t (t.id)}
              <button type="button" role="menuitem" tabindex="-1" title={t.label} onclick={() => chooseTarget(t.id)}>
                <Icon name="folder" size="s" /><span class="ctxlabel">{t.label}</span>
              </button>
            {/each}
          </div>
        {/if}
      {/if}
      {#if ondelete}
        <div class="ctxsep" role="separator"></div>
        <button type="button" role="menuitem" tabindex="-1" class="danger" onclick={chooseDelete} data-testid="ctx-loeschen">
          <Icon name="trash" size="s" />Löschen{menu.ids.length > 1 ? ` (${menu.ids.length})` : ""}
        </button>
      {/if}
    </div>
  {/if}
  {#if msgDrag.active}
    <div class="dragghost" aria-hidden="true" style:left="{msgDrag.x + 12}px" style:top="{msgDrag.y + 12}px" data-testid="zieh-hinweis">
      <Icon name="folder" size="s" />{msgDrag.label}
    </div>
  {/if}
</section>

<style>
  .ctxmenu {
    position: fixed;
    z-index: 50;
    min-width: 220px;
    padding: var(--sp-1);
    display: grid;
    border-radius: var(--radius-m);
    background: var(--bg-content);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow-dialog);
  }
  .ctxmenu button {
    display: flex;
    /* Hover über die volle Breite, auch bei kurzen Einträgen (#171). */
    width: 100%;
    box-sizing: border-box;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-2);
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: default;
  }
  .ctxmenu button:hover,
  .ctxmenu button:focus-visible {
    background: var(--sel-bg);
    color: var(--on-accent);
    outline: none;
  }
  .ctxmenu button.danger:not(:hover):not(:focus-visible) {
    color: var(--danger);
  }
  .ctxmenu button[aria-disabled="true"] {
    opacity: 0.5;
  }
  .ctxmore {
    margin-left: auto;
    display: inline-flex;
    font-size: var(--fs-xs);
  }
  .ctxhint {
    margin: 0;
    max-width: 240px;
    padding: 0 var(--sp-2) var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .submenu {
    width: 240px;
    min-width: 0;
    box-sizing: border-box;
    max-height: calc(100vh - 16px);
    overflow-y: auto;
    align-content: start;
    grid-auto-rows: max-content;
  }
  .ctxlabel {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ctxsep {
    height: 1px;
    margin: var(--sp-1) var(--sp-2);
    background: var(--line);
  }
  .special {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--sp-3) var(--sp-4);
  }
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
    flex: 0 1 auto;
    max-width: 45%;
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
  /* Suchfeld füllt die restliche Breite der Kopfzeile (folgt der
     Spaltenbreite, auch beim Ziehen und bei eingeklapptem Lesebereich). */
  .search {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    border-radius: var(--radius-m);
    padding: 0 10px;
    background: var(--bg-subtle);
    color: var(--text-2);
    flex: 1 1 0;
    min-width: 0;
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
  .filters {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-2);
    line-height: 1.6;
  }
  .filters code {
    font-family: var(--font-mono);
    font-size: inherit;
  }
  .server {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }
  .server .hint {
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .searchbar {
    flex: none;
    padding: var(--sp-2) var(--sp-3) var(--sp-1);
    border-bottom: 1px solid var(--line);
    display: grid;
    gap: var(--sp-1);
  }
  .seg {
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-m);
    background: var(--bg-subtle);
  }
  .seg button {
    flex: 1;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: var(--fs-xs);
    padding: 3px 6px;
    border-radius: calc(var(--radius-m) - 2px);
    min-height: 22px;
  }
  .seg button[aria-checked="true"] {
    background: var(--bg-content);
    box-shadow: var(--shadow-s);
    font-weight: 600;
  }
  .status {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .status .err {
    color: var(--danger);
  }
  .place {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-xs);
    color: var(--text-2);
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
  }
  .sel .place {
    color: inherit;
    opacity: 0.85;
  }
  .snip mark {
    background: var(--mark-bg);
    color: inherit;
    border-radius: 2px;
    padding: 0 1px;
  }
  .sel .snip mark {
    background: rgb(255 255 255 / 0.28);
  }
  .empty {
    padding: var(--sp-4);
  }
  .more {
    display: flex;
    justify-content: center;
    padding: var(--sp-1) var(--sp-2) var(--sp-2);
  }
  .more .hint {
    margin: 0;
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
  /* Konversationsansicht: Antworten eingerückt, Pfeil zum Aufklappen. */
  .row.child {
    margin-left: 18px;
  }
  .twisty {
    position: absolute;
    left: 2px;
    bottom: 8px;
    width: 18px;
    height: 18px;
    min-height: 0;
    padding: 0;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-2);
  }
  .twisty:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .twisty :global(svg) {
    transition: transform 120ms ease;
  }
  .twisty.open :global(svg) {
    transform: rotate(90deg);
  }
  .sel .twisty {
    color: inherit;
  }
  .count {
    display: inline-block;
    margin-left: var(--sp-1);
    padding: 0 6px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 600;
    line-height: 16px;
    vertical-align: 1px;
  }
  .sel .count {
    background: color-mix(in srgb, var(--on-accent) 22%, transparent);
    color: var(--on-accent);
  }
  @media (prefers-reduced-motion: reduce) {
    .twisty :global(svg) {
      transition: none;
    }
  }
  /* Gemeinsamer Posteingang: Kontofarbe als Balken (Text für Screenreader in der Zeile). */
  .row.acct {
    box-shadow: inset 4px 0 0 var(--acc);
  }
  .row.dragged {
    opacity: 0.6;
  }
  /* Hinweis am Zeiger beim Ziehen auf einen Ordner (keine Übergänge). */
  .dragghost {
    position: fixed;
    z-index: 50;
    pointer-events: none;
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    max-width: 280px;
    padding: var(--sp-1) var(--sp-2);
    border-radius: var(--radius-s);
    background: var(--sel-bg);
    color: var(--on-accent);
    font-size: var(--fs-s);
    box-shadow: var(--shadow-s);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .from {
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    display: flex;
    align-items: center;
    gap: 3px;
    min-width: 0;
  }
  .from-text {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* Markierte Nachrichten (#169): Schriftfarbe aus den Einstellungen
   * (Darstellung); ausgewählt bleibt die Schrift auf dem Akzent lesbar. */
  .row.flagged:not(.sel) .from-text,
  .row.flagged:not(.sel) .subj-text {
    color: var(--flag-text, inherit);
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
  /* Beantwortet/Weitergeleitet (#152), links neben dem Namen (#169) */
  .mark {
    display: inline-flex;
    flex: none;
    color: var(--accent);
  }
  .sel .mark {
    color: var(--on-accent);
  }
  .labels {
    grid-column: 1 / -1;
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    min-width: 0;
  }
  .lab {
    font-size: var(--fs-xs);
    line-height: 16px;
    padding: 0 6px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text-2);
    white-space: nowrap;
  }
  .lab {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .ldot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  .sel .ldot {
    box-shadow: 0 0 0 1px var(--on-accent);
  }
  .sel .lab {
    background: color-mix(in srgb, var(--on-accent) 22%, transparent);
    color: var(--on-accent);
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
  /* Auswahlkästchen: beim Überfahren oder während einer Mehrfachauswahl. */
  /* Auswahlkästchen senkrecht mittig (Issue #91). */
  .pick {
    position: absolute;
    left: 5px;
    top: 50%;
    transform: translateY(-50%);
    width: 13px;
    height: 13px;
    min-height: 0;
    margin: 0;
    padding: 0;
    opacity: 0;
    accent-color: var(--accent);
  }
  .row:hover .pick,
  .picking .pick {
    opacity: 1;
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
  /* Fahne unten links, damit sie das mittige Auswahlkästchen nicht verdeckt. */
  .flag {
    position: absolute;
    left: 6px;
    bottom: 10px;
    color: var(--flag);
    display: flex;
  }
  .sel .flag {
    color: var(--on-accent);
  }
</style>
