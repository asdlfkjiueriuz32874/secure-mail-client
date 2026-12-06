<script lang="ts">
  // Seitenleiste: Konten mit auf- und zuklappbaren Ordnern (Unterordner über
  // den Hierarchie-Trenner des Servers), lokale Entwürfe und Postausgang.
  import type * as api from "./api";
  import { folderLabel, listDate } from "./format";
  import RelayStatus from "./RelayStatus.svelte";
  import Icon from "./Icon.svelte";
  import { msgDrag } from "./messageDrag.svelte";
  import ModeSwitch, { type Mode } from "./ModeSwitch.svelte";

  type Place =
    | { kind: "folder"; accountId: string; folderId: number }
    | { kind: "drafts"; accountId: string }
    | { kind: "outbox"; accountId: string };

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
  } = $props();

  const canDrop = (accountId: string, f: api.Folder) =>
    droptargets &&
    f.selectable &&
    current?.kind === "folder" &&
    current.accountId === accountId &&
    current.folderId !== f.id;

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
    current.accountId === p.accountId &&
    (p.kind !== "folder" || (current.kind === "folder" && current.folderId === p.folderId));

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
      <button type="button" class="iconbtn" title="Neue Nachricht" aria-label="Neue Nachricht" onclick={() => oncompose(current?.accountId ?? firstAccount)}>
        <Icon name="compose" />
      </button>
    {/if}
  </div>

  <ModeSwitch {mode} {onmode} />

  <nav class="scroll" aria-label="Ordner">
    {#if accounts.length === 0}
      <p class="hint pad">Noch kein Konto. Lege unter „Einstellungen“ ein Konto an.</p>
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
                    <button type="button" class="folder" disabled={!n.f.selectable} aria-current={isCurrent(place) ? "true" : undefined} onclick={() => onselect(place)}>
                      <span class="ic"><Icon name={iconFor(n.f)} /></span>
                      <span class="lbl">{n.label}</span>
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

<style>
  .item.droptarget {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
    border-radius: var(--radius-s);
  }
  .newfolder {
    display: grid;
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
