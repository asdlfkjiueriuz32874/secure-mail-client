<script lang="ts">
  // Seitenleiste: Konten mit auf- und zuklappbaren Ordnern (Unterordner über
  // den Hierarchie-Trenner des Servers), lokale Entwürfe und Postausgang.
  import type * as api from "./api";
  import { tick } from "svelte";
  import { folderLabel, listDate } from "./format";
  import RelayStatus from "./RelayStatus.svelte";
  import Icon from "./Icon.svelte";
  import { msgDrag } from "./messageDrag.svelte";
  import ModeSwitch, { type Mode } from "./ModeSwitch.svelte";

  type Place =
    | { kind: "folder"; accountId: string; folderId: number }
    | { kind: "drafts"; accountId: string }
    | { kind: "outbox"; accountId: string }
    | { kind: "unified" };

  let {
    accounts,
    folders,
    current,
    syncing,
    onselect,
    onsync,
    oncompose,
    onsettings,
    onlock,
    mode = "mail",
    onmode = () => {},
    lastSync = {},
    oncreatefolder,
    droptargets = false,
    favorites = [],
    showUnified = false,
    accountColors = {},
    onfavorites,
    onsyncfolder,
    onmarkread,
    onrenamefolder,
    ondeletecheck,
    ondeletefolder,
  }: {
    accounts: api.Account[];
    folders: Record<string, api.Folder[]>;
    current: Place | null;
    syncing: Set<string>;
    onselect: (p: Place) => void;
    onsync: (accountId: string) => void;
    oncompose: (accountId: string) => void;
    onsettings: () => void;
    onlock: () => void;
    mode?: Mode;
    onmode?: (m: Mode) => void;
    /** Letzter erfolgreicher Abgleich je Konto (Sekunden). */
    lastSync?: Record<string, number | null>;
    /** Ordner anlegen (Server); fehlt die Funktion, gibt es den Knopf nicht. */
    oncreatefolder?: (accountId: string, parentId: number | null, name: string) => Promise<unknown>;
    /** Ordner als Ziel für gezogene Nachrichten anbieten (siehe
     *  messageDrag.svelte.ts; Ablegen löst die Nachrichtenliste aus). */
    droptargets?: boolean;
    /** Favoriten-Ordner in Reihenfolge (Feature 39). */
    favorites?: api.Favorite[];
    /** „Alle Posteingänge“ anbieten (ab zwei Konten). */
    showUnified?: boolean;
    /** Anzeigefarbe je Konto (CSS-Farbe). */
    accountColors?: Record<string, string>;
    /** Favoriten geändert (hinzugefügt, entfernt, sortiert). */
    onfavorites?: (list: api.Favorite[]) => void;
    /** Kontextmenü „Ordner abgleichen“. */
    onsyncfolder?: (accountId: string, folderId: number) => void;
    /** Kontextmenü „Alle als gelesen markieren“ (`null`: alle Posteingänge). */
    onmarkread?: (target: { accountId: string; folderId: number } | null) => void;
    /** Kontextmenü „Umbenennen …“ (Server; #137). */
    onrenamefolder?: (accountId: string, folderId: number, name: string) => Promise<unknown>;
    /** Vor „Löschen …“: Zahl der Nachrichten laut Server (#137). */
    ondeletecheck?: (accountId: string, folderId: number) => Promise<number>;
    /** Ordner löschen mit bestätigter Nachrichtenzahl (#137). */
    ondeletefolder?: (accountId: string, folderId: number, confirmed: number) => Promise<unknown>;
  } = $props();

  const curAccount = $derived(current && "accountId" in current ? current.accountId : null);
  const isFav = (accountId: string, folderId: number) =>
    favorites.some((f) => f.accountId === accountId && f.folderId === folderId);
  const unifiedUnread = $derived(
    accounts.reduce((n, a) => n + (folders[a.id] ?? []).filter((f) => f.specialUse === "inbox").reduce((m, f) => m + f.unread, 0), 0),
  );
  // Favoriten mit Ordner und Konto (fehlende Ordner entfallen in der Anzeige).
  const favRows = $derived(
    favorites.flatMap((fv) => {
      const f = folders[fv.accountId]?.find((x) => x.id === fv.folderId);
      const acc = accounts.find((a) => a.id === fv.accountId);
      return f && acc ? [{ ...fv, f, acc }] : [];
    }),
  );

  function toggleFavorite(accountId: string, folderId: number) {
    if (!onfavorites) return;
    const next = isFav(accountId, folderId)
      ? favorites.filter((f) => !(f.accountId === accountId && f.folderId === folderId))
      : [...favorites, { accountId, folderId }];
    onfavorites(next);
  }

  // Sortieren der Favoriten per Tastatur (Alt+↑/↓) mit Ansage.
  let favAnnounce = $state("");
  function favKey(e: KeyboardEvent, i: number) {
    if (!onfavorites || !e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    const j = e.key === "ArrowUp" ? i - 1 : i + 1;
    if (j < 0 || j >= favorites.length) return;
    e.preventDefault();
    const next = [...favorites];
    [next[i], next[j]] = [next[j]!, next[i]!];
    onfavorites(next);
    const r = favRows[i];
    favAnnounce = r ? `${folderLabel(r.f)} (${r.acc.name}) an Position ${j + 1} von ${favorites.length}` : "";
    void tick().then(() => document.querySelectorAll<HTMLElement>('[data-testid="favorit"]')[j]?.focus());
  }

  // Kontextmenü an Ordnern (Rechtsklick, Kontextmenü-Taste, Umschalt+F10).
  type MenuTarget = { kind: "unified" } | { kind: "folder"; accountId: string; f: api.Folder };
  let menu = $state<{ x: number; y: number; target: MenuTarget; from: HTMLElement | null } | null>(null);
  let menuEl = $state<HTMLDivElement | null>(null);

  function openMenu(target: MenuTarget, x: number, y: number, from: HTMLElement | null) {
    menu = { x, y, target, from };
    void tick().then(() => menuEl?.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])')?.focus());
  }
  function ctxMouse(e: MouseEvent, target: MenuTarget) {
    e.preventDefault();
    openMenu(target, e.clientX, e.clientY, e.currentTarget as HTMLElement);
  }
  function ctxKey(e: KeyboardEvent, target: MenuTarget) {
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      openMenu(target, r.left + 24, r.top + r.height / 2, e.currentTarget as HTMLElement);
    }
  }
  function closeMenu(refocus = true) {
    const from = menu?.from;
    menu = null;
    if (refocus) from?.focus();
  }
  function menuKey(e: KeyboardEvent) {
    const items = [...(menuEl?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [])];
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      closeMenu();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = items.length;
      items[(i + (e.key === "ArrowDown" ? 1 : n - 1) + n) % n]?.focus();
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      items[e.key === "Home" ? 0 : items.length - 1]?.focus();
    }
  }
  function outside(e: PointerEvent) {
    if (menu && menuEl && !menuEl.contains(e.target as HTMLElement | null)) closeMenu(false);
  }
  /** Menüpunkt ausführen: Ziel vor dem Schließen festhalten. */
  function act(f: (t: Extract<MenuTarget, { kind: "folder" }>) => void, refocus = true) {
    const t = menu?.target;
    closeMenu(refocus);
    if (t?.kind === "folder") f(t);
  }
  function actAll(f: () => void) {
    closeMenu();
    f();
  }
  function newSubfolder(accountId: string, f: api.Folder) {
    closedAccounts = new Set([...closedAccounts].filter((x) => x !== accountId));
    newFolderFor = accountId;
    newFolderName = "";
    newFolderError = "";
    newFolderParent = String(f.id);
  }

  // Umbenennen und Löschen (#137). Spezialordner und Ordner mit
  // Unterordnern (nur Löschen) sind im Menü ausgegraut, mit Grund.
  const errText = (err: unknown, fallback: string) =>
    typeof err === "string" ? err : err instanceof Error ? err.message : fallback;
  const isProtected = (f: api.Folder) => f.specialUse !== null || f.name.toUpperCase() === "INBOX";
  const hasChildren = (accountId: string, f: api.Folder) =>
    !!f.delimiter && (folders[accountId] ?? []).some((x) => x.name.startsWith(f.name + f.delimiter));
  const leafName = (f: api.Folder) =>
    f.delimiter && f.displayName.includes(f.delimiter)
      ? f.displayName.slice(f.displayName.lastIndexOf(f.delimiter) + f.delimiter.length)
      : f.displayName;

  let renameFor = $state<{ accountId: string; f: api.Folder } | null>(null);
  let renameName = $state("");
  let renameBusy = $state(false);
  let renameError = $state("");

  function startRename(accountId: string, f: api.Folder) {
    closedAccounts = new Set([...closedAccounts].filter((x) => x !== accountId));
    newFolderFor = null;
    delFor = null;
    renameFor = { accountId, f };
    renameName = leafName(f);
    renameError = "";
  }
  async function submitRename(e: SubmitEvent) {
    e.preventDefault();
    const t = renameFor;
    if (!t || !onrenamefolder) return;
    renameBusy = true;
    renameError = "";
    try {
      await onrenamefolder(t.accountId, t.f.id, renameName);
      renameFor = null;
    } catch (err) {
      renameError = errText(err, "Ordner konnte nicht umbenannt werden.");
    } finally {
      renameBusy = false;
    }
  }

  let delFor = $state<{ accountId: string; f: api.Folder; count: number | null; busy: boolean; error: string } | null>(null);
  let delBox = $state<HTMLDivElement | null>(null);

  async function startDelete(accountId: string, f: api.Folder) {
    if (!ondeletecheck) return;
    closedAccounts = new Set([...closedAccounts].filter((x) => x !== accountId));
    newFolderFor = null;
    renameFor = null;
    delFor = { accountId, f, count: null, busy: true, error: "" };
    try {
      const n = await ondeletecheck(accountId, f.id);
      if (delFor?.f.id === f.id) delFor = { ...delFor, count: n, busy: false };
    } catch (err) {
      if (delFor?.f.id === f.id) delFor = { ...delFor, busy: false, error: errText(err, "Ordner kann nicht gelöscht werden.") };
    }
    await tick();
    delBox?.querySelector<HTMLButtonElement>("button:not([disabled])")?.focus();
  }
  async function confirmDelete() {
    const t = delFor;
    if (!t || t.count === null || !ondeletefolder) return;
    delFor = { ...t, busy: true, error: "" };
    try {
      await ondeletefolder(t.accountId, t.f.id, t.count);
      delFor = null;
    } catch (err) {
      if (delFor) delFor = { ...delFor, busy: false, error: errText(err, "Ordner konnte nicht gelöscht werden.") };
    }
  }
  function panelKey(e: KeyboardEvent, close: () => void) {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
  }

  const canDrop = (accountId: string, f: api.Folder) =>
    droptargets &&
    f.selectable &&
    ((current?.kind === "folder" && current.accountId === accountId && current.folderId !== f.id) ||
      (current?.kind === "unified" && f.specialUse !== "inbox"));

  // Neuer Ordner: Formular je Konto unter dem Kontonamen.
  let newFolderFor = $state<string | null>(null);
  let newFolderName = $state("");
  let newFolderParent = $state<string>("");
  let newFolderBusy = $state(false);
  let newFolderError = $state("");

  function openNewFolder(accountId: string) {
    newFolderFor = accountId;
    newFolderName = "";
    newFolderError = "";
    // Vorschlag: der gerade gewählte Ordner dieses Kontos als Oberordner.
    const cur = current?.kind === "folder" && current.accountId === accountId ? current.folderId : null;
    const parent = cur !== null ? (folders[accountId] ?? []).find((f) => f.id === cur && f.delimiter) : undefined;
    newFolderParent = parent ? String(parent.id) : "";
  }

  async function submitNewFolder(e: SubmitEvent) {
    e.preventDefault();
    if (!newFolderFor || !oncreatefolder) return;
    newFolderBusy = true;
    newFolderError = "";
    try {
      await oncreatefolder(newFolderFor, newFolderParent === "" ? null : Number(newFolderParent), newFolderName);
      newFolderFor = null;
    } catch (err) {
      newFolderError = typeof err === "string" ? err : err instanceof Error ? err.message : "Ordner konnte nicht angelegt werden.";
    } finally {
      newFolderBusy = false;
    }
  }

  // Auf-/Zuklappen nur für diese Sitzung.
  let closedAccounts = $state<Set<string>>(new Set());
  let closedFolders = $state<Set<string>>(new Set());

  const toggle = (set: Set<string>, key: string) => {
    const n = new Set(set);
    if (n.has(key)) n.delete(key);
    else n.add(key);
    return n;
  };

  type Node = {
    f: api.Folder;
    depth: number;
    label: string;
    hasChildren: boolean;
    hidden: boolean;
    /** Danach folgen „Entwürfe (lokal)“ und „Postausgang“: letzter Eintrag
     *  des Posteingangs samt Unterordnern. */
    localAfter: boolean;
  };

  /** Ordner als Baum (Sonderordner zuerst in Serverreihenfolge, dann alphabetisch). */
  function tree(accountId: string, list: api.Folder[]): Node[] {
    const special = list.filter((f) => f.specialUse);
    const normal = list.filter((f) => !f.specialUse).sort((a, b) => a.name.localeCompare(b.name, "de"));
    const names = new Set(list.map((f) => f.name));
    const parentOf = (f: api.Folder) => {
      if (!f.delimiter) return null;
      const i = f.name.lastIndexOf(f.delimiter);
      if (i <= 0) return null;
      const p = f.name.slice(0, i);
      return names.has(p) ? p : null;
    };
    const depth = (f: api.Folder): number => {
      let d = 0;
      let p = parentOf(f);
      while (p && d < 8) {
        d++;
        const pf = list.find((x) => x.name === p);
        p = pf ? parentOf(pf) : null;
      }
      return d;
    };
    const hiddenBy = (f: api.Folder): boolean => {
      let p = parentOf(f);
      while (p) {
        if (closedFolders.has(`${accountId}/${p}`)) return true;
        const pf = list.find((x) => x.name === p);
        p = pf ? parentOf(pf) : null;
      }
      return false;
    };
    // Unterordner direkt nach ihrem Elternordner einsortieren, auch unter
    // Sonderordnern (z. B. INBOX/Projekte direkt unter dem Posteingang).
    const ordered: api.Folder[] = [];
    const placeChildren = (parent: string | null) => {
      for (const f of normal.filter((x) => parentOf(x) === parent)) {
        if (ordered.includes(f)) continue;
        ordered.push(f);
        placeChildren(f.name);
      }
    };
    for (const s of special) {
      ordered.push(s);
      placeChildren(s.name);
    }
    placeChildren(null);
    for (const f of normal) if (!ordered.includes(f)) ordered.push(f);
    // Lokale Einträge nach dem ganzen Posteingang-Teilbaum, nicht dazwischen.
    const inInbox = (f: api.Folder): boolean => {
      let p = parentOf(f);
      while (p) {
        const pf = list.find((x) => x.name === p);
        if (!pf) return false;
        if (pf.specialUse === "inbox") return true;
        p = parentOf(pf);
      }
      return false;
    };
    const inbox = ordered.findIndex((f) => f.specialUse === "inbox");
    let last = inbox;
    while (inbox >= 0 && last + 1 < ordered.length && inInbox(ordered[last + 1]!)) last++;
    return ordered.map((f, i) => {
      const d = f.delimiter;
      const label = f.specialUse ? folderLabel(f) : d && f.displayName.includes(d) ? f.displayName.slice(f.displayName.lastIndexOf(d) + 1) : f.displayName;
      return {
        f,
        depth: f.specialUse ? 0 : depth(f),
        label,
        hasChildren: list.some((x) => parentOf(x) === f.name),
        hidden: hiddenBy(f),
        localAfter: inbox >= 0 && i === last,
      };
    });
  }

  const ICONS: Record<string, string> = {
    inbox: "inbox",
    sent: "sent",
    drafts: "draft",
    trash: "trash",
    junk: "junk",
    archive: "archive",
  };
  const iconFor = (f: api.Folder) => ICONS[f.specialUse ?? ""] ?? "folder";

  const isCurrent = (p: Place) =>
    !!current &&
    current.kind === p.kind &&
    (p.kind === "unified" ||
      (current.kind !== "unified" &&
        current.accountId === p.accountId &&
        (p.kind !== "folder" || (current.kind === "folder" && current.folderId === p.folderId))));

  const firstAccount = $derived(accounts[0]?.id ?? null);
</script>

<aside class="sidebar" aria-label="Postfächer">
  <div class="titlebar" data-tauri-drag-region>
    <button type="button" class="iconbtn" title="Einstellungen öffnen (Strg/⌘ + ,)" aria-label="Einstellungen öffnen" onclick={onsettings} data-testid="einstellungen-oben">
      <Icon name="gear" />
    </button>
    <span class="tb-grow"></span>
    {#if firstAccount}
      <button type="button" class="iconbtn" title="Alle Konten abgleichen" aria-label="Alle Konten abgleichen" onclick={() => accounts.forEach((a) => onsync(a.id))}>
        <Icon name="sync" />
      </button>
      <button type="button" class="iconbtn" title="Neue Nachricht" aria-label="Neue Nachricht" onclick={() => oncompose(curAccount ?? firstAccount)}>
        <Icon name="compose" />
      </button>
    {/if}
  </div>

  <ModeSwitch {mode} {onmode} />

  <nav class="scroll" aria-label="Ordner">
    {#if accounts.length === 0}
      <p class="hint pad">Noch kein Konto. Lege unter „Einstellungen“ ein Konto an.</p>
    {/if}
    {#if showUnified || favRows.length > 0}
      {@const fopen = !closedAccounts.has("#fav")}
      <div class="account favorites">
        <div class="acc-head">
          <button type="button" class="acc-toggle" aria-expanded={fopen} onclick={() => (closedAccounts = toggle(closedAccounts, "#fav"))}>
            <Icon name={fopen ? "chevronDown" : "chevronRight"} size="s" />
            <span class="acc-name">Favoriten</span>
          </button>
          {#if favRows.length > 1}<span class="busy" aria-hidden="true">Alt+↑/↓ sortiert</span>{/if}
        </div>
        {#if fopen}
          <ul aria-label="Favoriten" data-testid="favoriten">
            {#if showUnified}
              {@const up = { kind: "unified" } as const}
              <li>
                <div class="item" class:active={isCurrent(up)} style:--depth={0}>
                  <span class="twisty-space"></span>
                  <button
                    type="button"
                    class="folder"
                    aria-current={isCurrent(up) ? "true" : undefined}
                    onclick={() => onselect(up)}
                    oncontextmenu={(e) => ctxMouse(e, up)}
                    onkeydown={(e) => ctxKey(e, up)}
                    data-testid="alle-posteingaenge"
                  >
                    <span class="ic"><Icon name="inbox" /></span>
                    <span class="lbl">Alle Posteingänge</span>
                    {#if unifiedUnread > 0}<span class="badge" aria-label={`${unifiedUnread} ungelesen`}>{unifiedUnread}</span>{/if}
                  </button>
                </div>
              </li>
            {/if}
            {#each favRows as r, i (`${r.accountId}/${r.folderId}`)}
              {@const place = { kind: "folder", accountId: r.accountId, folderId: r.folderId } as const}
              {@const target = { kind: "folder", accountId: r.accountId, f: r.f } as const}
              <li>
                <div
                  class="item"
                  class:active={isCurrent(place)}
                  class:droptarget={msgDrag.active && msgDrag.over?.folderId === r.folderId && msgDrag.over?.accountId === r.accountId}
                  style:--depth={0}
                  data-drop-folder={canDrop(r.accountId, r.f) ? r.folderId : undefined}
                  data-drop-account={canDrop(r.accountId, r.f) ? r.accountId : undefined}
                >
                  <span class="twisty-space"></span>
                  <button
                    type="button"
                    class="folder"
                    disabled={!r.f.selectable}
                    aria-current={isCurrent(place) ? "true" : undefined}
                    aria-label={`${folderLabel(r.f)}, Konto ${r.acc.name}${r.f.unread > 0 ? `, ${r.f.unread} ungelesen` : ""}`}
                    onclick={() => onselect(place)}
                    oncontextmenu={(e) => ctxMouse(e, target)}
                    onkeydown={(e) => {
                      ctxKey(e, target);
                      favKey(e, i);
                    }}
                    data-testid="favorit"
                  >
                    <span class="ic"><Icon name={iconFor(r.f)} /></span>
                    <span class="lbl">{folderLabel(r.f)}</span>
                    <span class="acchint">{#if accountColors[r.accountId]}<span class="adot" style:--acc={accountColors[r.accountId]}></span>{/if}{r.acc.name}</span>
                    {#if r.f.unread > 0}<span class="badge" class:quiet={r.f.specialUse !== "inbox"}>{r.f.unread}</span>{/if}
                  </button>
                </div>
              </li>
            {/each}
          </ul>
          <p class="sr-only" aria-live="polite">{favAnnounce}</p>
        {/if}
      </div>
    {/if}
    {#each accounts as a (a.id)}
      {@const open = !closedAccounts.has(a.id)}
      <div class="account">
        <div class="acc-head">
          <button
            type="button"
            class="acc-toggle"
            aria-expanded={open}
            onclick={() => (closedAccounts = toggle(closedAccounts, a.id))}
            title={a.email}
          >
            <Icon name={open ? "chevronDown" : "chevronRight"} size="s" />
            {#if showUnified && accountColors[a.id]}<span class="adot" style:--acc={accountColors[a.id]} aria-hidden="true"></span>{/if}
            <span class="acc-name">{a.name}</span>
          </button>
          {#if oncreatefolder}
            <button
              type="button"
              class="iconbtn small-icon"
              aria-label={`Neuer Ordner in ${a.name}`}
              title="Neuer Ordner"
              aria-expanded={newFolderFor === a.id}
              onclick={() => (newFolderFor === a.id ? (newFolderFor = null) : openNewFolder(a.id))}
              data-testid="ordner-neu"
            >
              <Icon name="plus" size="s" />
            </button>
          {/if}
          {#if syncing.has(a.id)}
            <span class="busy spin" role="status" title="Abgleich läuft"><Icon name="sync" size="s" label="Abgleich läuft" /></span>
          {:else if lastSync[a.id]}
            <span class="busy" title={`Zuletzt abgeglichen: ${listDate(lastSync[a.id]!)}`} data-testid="zuletzt">{listDate(lastSync[a.id]!)}</span>
          {/if}
        </div>
        {#if newFolderFor === a.id}
          <form class="newfolder" onsubmit={submitNewFolder} aria-label={`Neuer Ordner in ${a.name}`}>
            <label>Name
              <!-- svelte-ignore a11y_autofocus -->
              <input bind:value={newFolderName} maxlength="100" required autofocus data-testid="ordner-name" />
            </label>
            <label>In
              <select bind:value={newFolderParent} data-testid="ordner-ober">
                <option value="">Oberste Ebene</option>
                {#each tree(a.id, folders[a.id] ?? []) as n (n.f.id)}
                  {#if n.f.delimiter}
                    <option value={String(n.f.id)}>{"  ".repeat(n.depth)}{n.label}</option>
                  {/if}
                {/each}
              </select>
            </label>
            <div class="nf-actions">
              <button type="submit" class="small" disabled={newFolderBusy}>{newFolderBusy ? "Wird angelegt …" : "Anlegen"}</button>
              <button type="button" class="small secondary" onclick={() => (newFolderFor = null)} disabled={newFolderBusy}>Abbrechen</button>
            </div>
            {#if newFolderError}<p class="error" role="alert">{newFolderError}</p>{/if}
          </form>
        {/if}
        {#if renameFor?.accountId === a.id}
          {@const rf = renameFor.f}
          <form
            class="newfolder"
            onsubmit={submitRename}
            aria-label={`Ordner ${folderLabel(rf)} umbenennen`}
            data-testid="ordner-umbenennen"
          >
            <label>Neuer Name für „{leafName(rf)}“
              <!-- svelte-ignore a11y_autofocus -->
              <input
                bind:value={renameName}
                maxlength="100"
                required
                autofocus
                onkeydown={(e) => panelKey(e, () => (renameFor = null))}
                data-testid="umbenennen-name"
              />
            </label>
            {#if rf.delimiter && (folders[a.id] ?? []).some((x) => x.name.startsWith(rf.name + rf.delimiter))}
              <p class="hint">Unterordner werden mit umbenannt.</p>
            {/if}
            <div class="nf-actions">
              <button type="submit" class="small" disabled={renameBusy} data-testid="umbenennen-ok">{renameBusy ? "Wird umbenannt …" : "Umbenennen"}</button>
              <button type="button" class="small secondary" onclick={() => (renameFor = null)} disabled={renameBusy}>Abbrechen</button>
            </div>
            {#if renameError}<p class="error" role="alert">{renameError}</p>{/if}
          </form>
        {/if}
        {#if delFor?.accountId === a.id}
          {@const d = delFor}
          <div
            class="newfolder"
            role="alertdialog"
            aria-labelledby="ordner-loeschen-titel"
            aria-describedby="ordner-loeschen-text"
            tabindex="-1"
            bind:this={delBox}
            onkeydown={(e) => panelKey(e, () => (delFor = null))}
            data-testid="ordner-loeschen"
          >
            <strong id="ordner-loeschen-titel">Ordner „{folderLabel(d.f)}“ löschen?</strong>
            <p id="ordner-loeschen-text" class="hint" aria-live="polite">
              {#if d.count === null && d.busy}
                Nachrichten werden gezählt …
              {:else if d.count === 0}
                Der Ordner ist leer. Er wird auf dem Server gelöscht.
              {:else if d.count !== null}
                Der Ordner enthält {d.count === 1 ? "1 Nachricht" : `${d.count} Nachrichten`}. Sie werden mit dem Ordner auf dem Server
                endgültig gelöscht (nicht in den Papierkorb).
              {/if}
            </p>
            <div class="nf-actions">
              <button type="button" class="small danger" disabled={d.busy || d.count === null} onclick={() => void confirmDelete()} data-testid="loeschen-ok">
                {d.busy && d.count !== null ? "Wird gelöscht …" : "Löschen"}
              </button>
              <button type="button" class="small secondary" onclick={() => (delFor = null)} disabled={d.busy && d.count !== null}>Abbrechen</button>
            </div>
            {#if d.error}<p class="error" role="alert">{d.error}</p>{/if}
          </div>
        {/if}
        {#if open}
          <ul aria-label={`Ordner von ${a.name}`}>
            {#each tree(a.id, folders[a.id] ?? []) as n (n.f.id)}
              {#if !n.hidden}
                {@const place = { kind: "folder", accountId: a.id, folderId: n.f.id } as const}
                <li>
                  <div
                    class="item"
                    class:active={isCurrent(place)}
                    class:droptarget={msgDrag.active && msgDrag.over?.folderId === n.f.id && msgDrag.over?.accountId === a.id}
                    style:--depth={n.depth}
                    data-drop-folder={canDrop(a.id, n.f) ? n.f.id : undefined}
                    data-drop-account={canDrop(a.id, n.f) ? a.id : undefined}
                  >
                    {#if n.hasChildren}
                      <button
                        type="button"
                        class="twisty"
                        aria-label={`Unterordner von ${n.label}`}
                        aria-expanded={!closedFolders.has(`${a.id}/${n.f.name}`)}
                        onclick={() => (closedFolders = toggle(closedFolders, `${a.id}/${n.f.name}`))}
                      >
                        <Icon name={closedFolders.has(`${a.id}/${n.f.name}`) ? "chevronRight" : "chevronDown"} size="s" />
                      </button>
                    {:else}
                      <span class="twisty-space"></span>
                    {/if}
                    <button
                      type="button"
                      class="folder"
                      disabled={!n.f.selectable}
                      aria-current={isCurrent(place) ? "true" : undefined}
                      onclick={() => onselect(place)}
                      oncontextmenu={(e) => ctxMouse(e, { kind: "folder", accountId: a.id, f: n.f })}
                      onkeydown={(e) => ctxKey(e, { kind: "folder", accountId: a.id, f: n.f })}
                    >
                      <span class="ic"><Icon name={iconFor(n.f)} /></span>
                      <span class="lbl">{n.label}</span>
                      {#if isFav(a.id, n.f.id)}<span class="favstar" title="Favorit"><Icon name="star" size="s" label="Favorit" /></span>{/if}
                      {#if n.f.unread > 0}
                        <span class="badge" class:quiet={n.f.specialUse !== "inbox"} aria-label={`${n.f.unread} ungelesen`}>{n.f.unread}</span>
                      {/if}
                    </button>
                  </div>
                </li>
              {/if}
              {#if n.localAfter}
                  {@const ob = { kind: "outbox", accountId: a.id } as const}
                  {@const dr = { kind: "drafts", accountId: a.id } as const}
                  <li>
                    <div class="item" class:active={isCurrent(dr)} style:--depth={0}>
                      <span class="twisty-space"></span>
                      <button type="button" class="folder" aria-current={isCurrent(dr) ? "true" : undefined} onclick={() => onselect(dr)}>
                        <span class="ic"><Icon name="draft" /></span><span class="lbl">Entwürfe (lokal)</span>
                      </button>
                    </div>
                  </li>
                  <li>
                    <div class="item" class:active={isCurrent(ob)} style:--depth={0}>
                      <span class="twisty-space"></span>
                      <button type="button" class="folder" aria-current={isCurrent(ob) ? "true" : undefined} onclick={() => onselect(ob)}>
                        <span class="ic"><Icon name="outbox" /></span><span class="lbl">Postausgang</span>
                      </button>
                    </div>
                  </li>
              {/if}
            {/each}
          </ul>
        {/if}
      </div>
    {/each}
  </nav>

  {#if menu}
    {@const t = menu.target}
    <div
      class="ctxmenu"
      role="menu"
      tabindex="-1"
      aria-label={t.kind === "unified" ? "Alle Posteingänge" : `Ordner ${folderLabel(t.f)}`}
      style:left="{Math.min(menu.x, (typeof window === "undefined" ? 9999 : window.innerWidth) - 250)}px"
      style:top="{Math.min(menu.y, (typeof window === "undefined" ? 9999 : window.innerHeight) - 170)}px"
      bind:this={menuEl}
      onkeydown={menuKey}
      data-testid="ordner-menue"
    >
      {#if t.kind === "folder"}
        {#if onfavorites}
          <button type="button" role="menuitem" tabindex="-1" onclick={() => act((x) => toggleFavorite(x.accountId, x.f.id))} data-testid="ctx-favorit">
            <Icon name="star" size="s" />{isFav(t.accountId, t.f.id) ? "Aus Favoriten entfernen" : "Zu Favoriten hinzufügen"}
          </button>
        {/if}
        {#if oncreatefolder && t.f.delimiter}
          <button type="button" role="menuitem" tabindex="-1" onclick={() => act((x) => newSubfolder(x.accountId, x.f), false)} data-testid="ctx-unterordner">
            <Icon name="plus" size="s" />Neuer Unterordner …
          </button>
        {/if}
        {#if onrenamefolder}
          {@const why = isProtected(t.f) ? "Spezialordner" : ""}
          <button
            type="button"
            role="menuitem"
            tabindex="-1"
            aria-disabled={why ? "true" : undefined}
            title={why ? "Spezialordner lassen sich nicht umbenennen" : undefined}
            onclick={() => !why && act((x) => startRename(x.accountId, x.f), false)}
            data-testid="ctx-umbenennen"
          >
            <Icon name="edit" size="s" />Umbenennen …{#if why}<span class="why">{why}</span>{/if}
          </button>
        {/if}
        {#if ondeletefolder && ondeletecheck}
          {@const why = isProtected(t.f) ? "Spezialordner" : hasChildren(t.accountId, t.f) ? "hat Unterordner" : ""}
          <button
            type="button"
            role="menuitem"
            tabindex="-1"
            aria-disabled={why ? "true" : undefined}
            title={why === "Spezialordner" ? "Spezialordner lassen sich nicht löschen" : why ? "Erst die Unterordner löschen oder verschieben" : undefined}
            onclick={() => !why && act((x) => void startDelete(x.accountId, x.f), false)}
            data-testid="ctx-loeschen"
          >
            <Icon name="trash" size="s" />Löschen …{#if why}<span class="why">{why}</span>{/if}
          </button>
        {/if}
        {#if onsyncfolder && t.f.selectable}
          <button type="button" role="menuitem" tabindex="-1" disabled={syncing.has(t.accountId)} onclick={() => act((x) => onsyncfolder(x.accountId, x.f.id))} data-testid="ctx-abgleichen">
            <Icon name="sync" size="s" />Ordner abgleichen
          </button>
        {/if}
        {#if onmarkread && t.f.selectable}
          <button type="button" role="menuitem" tabindex="-1" disabled={t.f.unread === 0} onclick={() => act((x) => onmarkread({ accountId: x.accountId, folderId: x.f.id }))} data-testid="ctx-alle-gelesen">
            <Icon name="unread" size="s" />Alle als gelesen markieren
          </button>
        {/if}
      {:else}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => actAll(() => accounts.forEach((a) => onsync(a.id)))} data-testid="ctx-abgleichen">
          <Icon name="sync" size="s" />Alle Posteingänge abgleichen
        </button>
        {#if onmarkread}
          <button type="button" role="menuitem" tabindex="-1" disabled={unifiedUnread === 0} onclick={() => actAll(() => onmarkread(null))} data-testid="ctx-alle-gelesen">
            <Icon name="unread" size="s" />Alle als gelesen markieren
          </button>
        {/if}
      {/if}
    </div>
  {/if}

  <div class="foot">
    <button type="button" class="iconbtn" onclick={onlock} title="Tresor sperren" aria-label="Tresor sperren">
      <Icon name="lock" />
    </button>
    <RelayStatus />
    <button type="button" class="iconbtn" onclick={onsettings} title="Einstellungen öffnen (Strg/⌘ + ,)" aria-label="Einstellungen öffnen">
      <Icon name="gear" />
    </button>
  </div>
</aside>

<svelte:window onpointerdown={outside} />

<style>
  .adot {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--acc);
    flex: none;
  }
  .acchint {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin-left: var(--sp-1);
    color: var(--text-2);
    font-size: var(--fs-s);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .favstar {
    display: inline-grid;
    color: var(--cal-yellow);
    margin-left: 2px;
  }
  .ctxmenu {
    position: fixed;
    z-index: 50;
    min-width: 230px;
    padding: var(--sp-1);
    display: grid;
    border-radius: var(--radius-m);
    background: var(--bg-content);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow-dialog);
  }
  .ctxmenu button {
    display: flex;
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
    min-height: 0;
  }
  .ctxmenu button:disabled,
  .ctxmenu button[aria-disabled="true"] {
    color: var(--text-disabled);
  }
  .ctxmenu .why {
    margin-left: auto;
    padding-left: var(--sp-3);
    font-size: var(--fs-s);
  }
  .ctxmenu button:not(:disabled):hover,
  .ctxmenu button:not(:disabled):focus-visible {
    background: var(--sel-bg);
    color: var(--on-accent);
    outline: none;
  }
  .item.droptarget {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
    border-radius: var(--radius-s);
  }
  .newfolder {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-2);
    margin: var(--sp-1) var(--sp-3) var(--sp-2);
    padding: var(--sp-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
    background: var(--bg-content);
  }
  .newfolder input,
  .newfolder select {
    width: 100%;
  }
  .nf-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  .small-icon {
    width: 22px;
    height: 22px;
    min-height: 0;
  }
  .sidebar {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-sidebar);
    border-right: 1px solid var(--line);
  }
  .titlebar {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-1);
    padding: 0 var(--sp-3) 0 calc(var(--traffic-inset) + var(--sp-3));
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
    padding: 0 var(--sp-2) var(--sp-3);
  }
  .pad {
    padding: var(--sp-2);
  }
  .account + .account {
    margin-top: var(--sp-2);
  }
  .acc-head {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-1) var(--sp-1);
  }
  .acc-toggle {
    all: unset;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-width: 0;
    flex: 1;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-2);
    cursor: pointer;
    border-radius: 4px;
  }
  .acc-toggle:focus-visible {
    outline: 2px solid var(--focus);
  }
  .acc-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .busy {
    font-size: var(--fs-xs);
    color: var(--text-2);
    display: inline-flex;
    align-items: center;
  }
  @media (prefers-reduced-motion: no-preference) {
    .spin :global(svg) {
      animation: drehen 1s linear infinite;
    }
  }
  @keyframes drehen {
    to {
      transform: rotate(360deg);
    }
  }
  .tb-grow {
    flex: 1;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    display: flex;
    align-items: center;
    height: var(--row-sidebar);
    border-radius: var(--radius-s);
    padding-left: calc(var(--depth, 0) * 14px);
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.active {
    background: var(--sel-inactive);
  }
  .twisty,
  .twisty-space {
    width: 18px;
    flex: none;
  }
  .twisty {
    all: unset;
    width: 18px;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
    cursor: pointer;
  }
  .twisty:focus-visible {
    outline: 2px solid var(--focus);
    border-radius: 4px;
  }
  .folder {
    all: unset;
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding-right: var(--sp-2);
    cursor: pointer;
    border-radius: var(--radius-s);
    color: var(--text);
  }
  .folder:focus-visible {
    outline: 2px solid var(--focus);
  }
  .folder:disabled {
    color: var(--text-disabled);
    cursor: default;
  }
  .ic {
    color: var(--accent);
    display: flex;
  }
  .lbl {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    min-width: 20px;
    height: 18px;
    padding: 0 6px;
    border-radius: 9px;
    background: var(--badge-bg);
    color: var(--on-accent);
    font-size: var(--fs-xs);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .badge.quiet {
    background: transparent;
    color: var(--text-2);
    font-weight: 500;
  }
  .foot {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    border-top: 1px solid var(--line);
    padding: var(--sp-2) var(--sp-3);
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  :global(.iconbtn) {
    all: unset;
    width: 28px;
    height: 26px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius-s);
    color: var(--text-2);
    cursor: pointer;
  }
  :global(.iconbtn:hover:not(:disabled):not([aria-disabled="true"])) {
    background: var(--bg-hover);
    color: var(--text);
  }
  :global(.iconbtn:focus-visible) {
    outline: 2px solid var(--focus);
  }
  :global(.iconbtn[aria-pressed="true"]) {
    color: var(--accent);
    background: var(--accent-soft);
  }
  :global(.iconbtn:disabled),
  :global(.iconbtn[aria-disabled="true"]) {
    opacity: 0.38;
    cursor: default;
  }
</style>
