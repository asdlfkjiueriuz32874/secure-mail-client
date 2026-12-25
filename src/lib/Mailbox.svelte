<script lang="ts">
  // Drei Spalten: Seitenleiste | Nachrichtenliste | Lesebereich.
  // - Die Liste lässt sich am Zieh-Griff zwischen Min- und Max-Breite ändern.
  // - Der Lesebereich lässt sich ein- und ausklappen (Knopf oder Strg/⌘+⇧+M);
  //   die Auswahl bleibt dabei erhalten.
  // - Das Suchfeld durchsucht den lokalen Index im Tresor (Ordner, Konto
  //   oder alle Konten). Treffer können aus anderen Ordnern stammen; die
  //   geöffnete Nachricht merkt sich deshalb ihren eigenen Fundort.
  // - Breite und Klapp-Zustand speichert der Kern in der App-Konfiguration,
  //   die zuletzt gewählte Nachricht im Tresor.
  import { onMount, tick } from "svelte";
  import { DwellTimer, READ_AFTER_MS } from "./dwell";
  import { htmlDefault, loadHtmlDefault } from "./htmlDefault.svelte";
  import { loadFlagColor } from "./flagColor.svelte";
  import ReaktionWahl from "./ReaktionWahl.svelte";
  import { accountColorKey, labelColor } from "./davcolors";
  import { loadReadAfter, readAfter } from "./readAfter.svelte";
  import PasswordPrompt from "./PasswordPrompt.svelte";
  import SaveContact from "./SaveContact.svelte";
  import IcsImport from "./IcsImport.svelte";
  import * as api from "./api";
  import { folderLabel, labelName } from "./format";
  import type { ListRow, SearchScope } from "./MessageList.svelte";
  import { prefs, LIST_DEFAULT, LIST_MAX, LIST_MIN } from "./prefs.svelte";
  import MessageView from "./MessageView.svelte";
  import MessageList from "./MessageList.svelte";
  import Sidebar from "./Sidebar.svelte";
  import Splitter from "./Splitter.svelte";
  import Compose from "./Compose.svelte";
  import Outbox from "./Outbox.svelte";
  import Drafts from "./Drafts.svelte";
  import Icon from "./Icon.svelte";
  import Loading from "./Loading.svelte";
  import { conversation, loadConversation } from "./conversation.svelte";
  import type { Mode } from "./ModeSwitch.svelte";
  import { emptyDraft, forwardDraft, fromStoredDraft, insertSignature, replyDraft, type ComposeDraft } from "./format";

  let {
    onsettings = () => {},
    onlock = () => {},
    onmode = () => {},
    composeTo = null,
  }: {
    onsettings?: () => void;
    onlock?: () => void;
    onmode?: (m: Mode) => void;
    /** Neue Nachricht öffnen: an diese Adresse (aus den Kontakten) bzw.
     *  vorbelegt aus einem mailto-Link (jedes neue Objekt öffnet einmal). */
    composeTo?: { address: string; cc?: string; bcc?: string; subject?: string; body?: string } | null;
  } = $props();

  type Place =
    | { kind: "folder"; accountId: string; folderId: number }
    | { kind: "drafts"; accountId: string }
    | { kind: "outbox"; accountId: string }
    | { kind: "unified" };

  // Rechter Bereich: Lesen oder Schreiben.
  let pane = $state<{ kind: "read" } | { kind: "compose"; accountId: string; draft: ComposeDraft }>({ kind: "read" });
  // Postausgang oder lokale Entwürfe stehen in der Liste (statt eines Ordners).
  let special = $state<{ kind: "drafts" | "outbox"; accountId: string } | null>(null);

  let accounts = $state<api.Account[]>([]);
  let folders = $state<Record<string, api.Folder[]>>({});
  let selected = $state<{ accountId: string; folderId: number } | null>(null);
  let messages = $state<(api.MessageRow & { accountId?: string; folderId?: number })[]>([]);

  // Gemeinsamer Posteingang, Favoriten, Kontofarben (Feature 39).
  let unified = $state(false);
  let favorites = $state<api.Favorite[]>([]);
  let colorKeys = $state<Record<string, string>>({});
  let chip = $state<string>("all");
  let unreadOnly = $state(false);
  /** Aufruf, der bei fehlender Funktion oder fehlendem Kern nicht wirft. */
  const safe = <T,>(f: () => Promise<T>, fallback: T): Promise<T> => Promise.resolve().then(f).catch(() => fallback);
  const showUnified = $derived(accounts.length >= 2);
  const accountColors = $derived(
    Object.fromEntries(accounts.map((a, i) => [a.id, `var(--cal-${accountColorKey(i, colorKeys[a.id])})`])) as Record<string, string>,
  );
  async function loadExtras() {
    favorites = await safe(() => api.favoritesGet(), [] as api.Favorite[]);
    colorKeys = (await safe(() => api.accountColorsGet(), {} as Record<string, string>)) ?? {};
  }
  async function saveFavorites(list: api.Favorite[]) {
    const before = favorites;
    favorites = list;
    try {
      favorites = await api.favoritesSet(list);
    } catch (e) {
      favorites = before;
      error = api.errorText(e);
    }
  }
  /** Konto und Ordner einer Nachricht der Liste (Treffer, gemeinsamer Posteingang oder gewählter Ordner). */
  function locOf(id: number): { accountId: string; folderId: number } | null {
    if (query.trim()) {
      const h = hits.find((x) => x.id === id);
      return h ? { accountId: h.accountId, folderId: h.folderId } : null;
    }
    if (unified) {
      const m = messages.find((x) => x.id === id);
      return m?.accountId && m.folderId !== undefined ? { accountId: m.accountId, folderId: m.folderId } : null;
    }
    return selected;
  }
  /** IDs nach Konto und Ordner gruppieren. */
  function groupIds(ids: number[]) {
    const groups = new Map<string, { accountId: string; folderId: number; ids: number[] }>();
    for (const id of ids) {
      const loc = locOf(id);
      if (!loc) continue;
      const key = `${loc.accountId}/${loc.folderId}`;
      const g = groups.get(key) ?? { ...loc, ids: [] };
      g.ids.push(id);
      groups.set(key, g);
    }
    return [...groups.values()];
  }
  const accountName = (id: string) => accounts.find((a) => a.id === id)?.name ?? "Konto";
  let openId = $state<number | null>(null);
  let reading = $state<api.ReadResult | null>(null);
  // Letzter Abgleich je Konto (Anzeige in der Seitenleiste).
  let lastSync = $state<Record<string, number | null>>({});
  // Passworteingabe von Hand (Schlüsselbund verweigert).
  let askPassword = $state<string | null>(null);
  // Dialoge aus dem Lesebereich (Etappe 10).
  let saveContact = $state<{ name: string; email: string } | null>(null);
  let importIcs = $state<{ accountId: string; messageId: number; index: number } | null>(null);

  async function loadSyncInfo() {
    try {
      const info = await api.mailSyncInfo();
      lastSync = Object.fromEntries(info.map((i) => [i.accountId, i.lastSync]));
    } catch {
      // Anzeige ist nicht wesentlich
    }
  }

  // Gelesen nach einstellbarer Verweildauer (Standard 3 s): nur die tatsächlich angezeigte Nachricht,
  // Wechsel bricht ab, ohne Fensterfokus pausiert der Zeitgeber.
  const dwell = new DwellTimer(READ_AFTER_MS, () => void markOpenRead());
  // Einstellbare Verweildauer (Einstellungen → Darstellung → Lesen).
  $effect(() => dwell.setDuration(readAfter.seconds * 1000));
  void loadReadAfter();
  let dwellFor: number | null = null;
  // Von Hand als ungelesen markiert: bis zum Öffnen einer anderen Nachricht
  // nicht automatisch wieder als gelesen markieren.
  let keepUnread = $state<number | null>(null);

  async function markOpenRead() {
    const at = openAt ?? selected;
    const id = dwellFor;
    if (!at || id === null || id !== openId) return;
    try {
      const r = await api.markRead(at.accountId, id);
      if (!r.changed) return;
      messages = messages.map((m) => (m.id === id ? { ...m, seen: true } : m));
      hits = hits.map((m) => (m.id === id ? { ...m, seen: true } : m));
      await loadFolders(at.accountId);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  $effect(() => {
    const id = openId;
    const shown = reading !== null && pane.kind === "read" && !prefs.readerCollapsed;
    const row = rows.find((m) => m.id === id);
    const unread = row ? !row.seen : true;
    if (id !== null && shown && unread && keepUnread !== id) {
      if (dwellFor !== id) {
        dwellFor = id;
        dwell.start(typeof document === "undefined" || document.hasFocus());
      }
    } else {
      dwellFor = null;
      dwell.cancel();
    }
  });
  let syncing = $state<Set<string>>(new Set());
  let error = $state("");
  // Fundort der geöffneten Nachricht (bei Suchtreffern ggf. ein anderer Ordner).
  let openAt = $state<{ accountId: string; folderId: number } | null>(null);

  // Lokale Suche
  let query = $state("");
  let scope = $state<SearchScope>("folder");
  let hits = $state<api.SearchHit[]>([]);
  let searching = $state(false);
  let pending = $state(0);
  let searchError = $state("");
  let searchTick = $state(0);
  let searchSeq = 0;
  // Server-Suche: Ergebnis gilt für genau diese Eingabe und diesen Ordner.
  let serverInfo = $state<string | null>(null);

  $effect(() => {
    const q = query.trim();
    const sc = scope;
    const sel = selected;
    void searchTick;
    const seq = ++searchSeq;
    serverInfo = null;
    if (!q) {
      hits = [];
      searching = false;
      searchError = "";
      pending = 0;
      return;
    }
    searching = true;
    const t = setTimeout(() => void runSearch(seq, q, sc, sel), 250);
    return () => clearTimeout(t);
  });

  async function runSearch(
    seq: number,
    q: string,
    sc: SearchScope,
    sel: { accountId: string; folderId: number } | null,
  ) {
    const accountId = sc === "all" || !sel ? null : sel.accountId;
    const folderId = sc === "folder" && sel ? sel.folderId : null;
    try {
      const r = await api.searchMessages(q, accountId, folderId);
      if (seq !== searchSeq) return;
      hits = r.hits;
      pending = r.pending;
      searchError = "";
    } catch (e) {
      if (seq !== searchSeq) return;
      hits = [];
      searchError = api.errorText(e);
    } finally {
      if (seq === searchSeq) searching = false;
    }
  }

  /** Ziel der Server-Suche (Konto · Ordner), vor dem Auslösen angezeigt. */
  const serverTarget = $derived.by(() => {
    if (!selected || !folder) return null;
    const acc = accounts.find((a) => a.id === selected!.accountId);
    return acc ? `${acc.name} · ${folderLabel(folder)}` : null;
  });

  async function runServerSearch() {
    const q = query.trim();
    const sel = selected;
    const target = serverTarget;
    if (!q || !sel || !target) return;
    const seq = ++searchSeq;
    searching = true;
    searchError = "";
    try {
      const r = await api.serverSearch(q, sel.accountId, sel.folderId);
      if (seq !== searchSeq) return;
      hits = r.hits;
      pending = 0;
      serverInfo = target;
    } catch (e) {
      if (seq !== searchSeq) return;
      searchError = api.errorText(e);
    } finally {
      if (seq === searchSeq) searching = false;
    }
  }

  function placeOf(h: api.SearchHit): string | undefined {
    if (scope === "folder") return undefined;
    const f = folders[h.accountId]?.find((x) => x.id === h.folderId);
    const name = f ? folderLabel(f) : h.folder;
    if (scope === "all" && accounts.length > 1) {
      const acc = accounts.find((a) => a.id === h.accountId);
      if (acc) return `${acc.name} · ${name}`;
    }
    return name;
  }

  const rows = $derived<ListRow[]>(
    query.trim()
      ? hits.map((h) => ({ ...h, place: placeOf(h) }))
      : unified
        ? messages.filter((m) => (chip === "all" || m.accountId === chip) && (!unreadOnly || !m.seen || m.id === openId))
        : messages,
  );

  // Konversationsansicht (Feature 33): Zuordnung Nachricht → Wurzel für
  // den gewählten Ordner; neu geladen, wenn sich die Nachrichten ändern.
  void loadConversation();
  let threadMap = $state<Map<number, number> | null>(null);
  const msgKey = $derived(messages.map((m) => m.id).join(","));
  $effect(() => {
    const on = conversation.on;
    const sel = selected;
    void msgKey;
    if (!on || !sel) {
      threadMap = null;
      return;
    }
    let stale = false;
    Promise.resolve()
      .then(() => api.messageThreads(sel.accountId, sel.folderId))
      .then((t) => {
        if (!stale) threadMap = new Map(t?.links ?? []);
      })
      .catch(() => {
        if (!stale) threadMap = null;
      });
    return () => {
      stale = true;
    };
  });

  const current = $derived<Place | null>(
    special ? { ...special } : unified ? { kind: "unified" } : selected ? { kind: "folder", ...selected } : null,
  );
  const unifiedUnread = $derived(
    accounts.reduce((n, a) => n + (folders[a.id] ?? []).filter((f) => f.specialUse === "inbox").reduce((m, f) => m + f.unread, 0), 0),
  );

  const folder = $derived(selected ? folders[selected.accountId]?.find((f) => f.id === selected!.folderId) : undefined);
  const account = $derived(selected ? accounts.find((a) => a.id === selected!.accountId) : undefined);
  const specialAccount = $derived(special ? accounts.find((a) => a.id === special!.accountId) : undefined);
  const listTitle = $derived(
    special
      ? special.kind === "outbox"
        ? "Postausgang"
        : "Entwürfe (lokal)"
      : unified
        ? "Alle Posteingänge"
        : folder
          ? folderLabel(folder)
          : "Nachrichten",
  );
  const listSubtitle = $derived(
    special
      ? (specialAccount?.name ?? "")
      : unified
        ? `${accounts.length} Konten${unifiedUnread > 0 ? ` · ${unifiedUnread} ungelesen` : ""}`
        : account
        ? `${account.name}${folder && folder.unread > 0 ? ` · ${folder.unread} ungelesen` : ""}`
        : "",
  );

  // Schreiben braucht den Lesebereich.
  function showPane(p: typeof pane) {
    pane = p;
    if (p.kind !== "read" && prefs.readerCollapsed) prefs.setReaderCollapsed(false);
  }

  // #193: Ein bereits offener Entwurf wird durch erneutes Klicken (auch
  // Doppelklick) nicht neu geladen; sonst gingen die letzten Eingaben verloren.
  function openStoredDraft(accountId: string, d: api.StoredDraft) {
    if (pane.kind === "compose" && pane.accountId === accountId && pane.draft.draftId === d.id) return;
    showPane({ kind: "compose", accountId, draft: fromStoredDraft(d) });
  }

  // #193: Entwurf aus dem IMAP-Entwurfsordner bearbeiten. Ergebnisse, die
  // nach einem Ordner-, Konto- oder Nachrichtenwechsel eintreffen, verfallen.
  const inDrafts = $derived(!special && !unified && folder?.specialUse === "drafts");
  let editRequest = 0;
  let editingMessage: number | null = null;
  async function editDraft(id: number) {
    const at = selected;
    if (!at || !inDrafts) return;
    if (editingMessage === id && pane.kind === "compose" && pane.accountId === at.accountId) return;
    const request = ++editRequest;
    error = "";
    try {
      const d = await api.editServerDraft(at.accountId, id);
      if (request !== editRequest || selected?.accountId !== at.accountId || selected.folderId !== at.folderId) return;
      editingMessage = id;
      openStoredDraft(at.accountId, d);
    } catch (e) {
      if (request === editRequest) error = api.errorText(e);
    }
  }

  /** Neue Fassung liegt auf dem Server; die alte verschwindet aus der Liste. */
  async function afterDraftSaved() {
    pane = { kind: "read" };
    editingMessage = null;
    openId = null;
    openAt = null;
    reading = null;
    await guard(loadMessages);
    await tick();
    listRef?.focusList();
  }

  // Neue Entwürfe erhalten die Signatur des Kontos (unter dem eigenen
  // Text, über dem Zitat). Fortgesetzte Entwürfe bleiben unverändert.
  async function signed(accountId: string, d: ComposeDraft): Promise<ComposeDraft> {
    const sig = await api.accountSignatureGet(accountId).catch(() => "");
    return { ...d, body: insertSignature(d.body, sig) };
  }

  // Vorbelegtes Schreibfenster (Kontakte, mailto-Link): jedes neue Objekt
  // öffnet genau einmal, sobald die Konten geladen sind.
  let composeReady = $state(false);
  let composeDone: object | null = null;
  $effect(() => {
    const c = composeTo;
    if (!composeReady || !c || c === composeDone) return;
    composeDone = c;
    const first = selected?.accountId ?? openAt?.accountId ?? accounts[0]?.id;
    if (!first) return;
    const fields = { to: c.address, cc: c.cc ?? "", bcc: c.bcc ?? "", subject: c.subject ?? "" };
    if (!fields.to && !fields.cc && !fields.bcc && !fields.subject && !c.body) {
      void compose(first);
      return;
    }
    void signed(first, { ...emptyDraft(), ...fields }).then((draft) =>
      // Text aus dem Link vor der Signatur.
      showPane({ kind: "compose", accountId: first, draft: { ...draft, body: (c.body ?? "") + draft.body } }),
    );
  });

  async function compose(accountId: string) {
    showPane({ kind: "compose", accountId, draft: await signed(accountId, emptyDraft()) });
  }

  async function reply(all: boolean) {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    const accountId = at.accountId;
    const own = [accounts.find((a) => a.id === accountId)?.email ?? ""];
    const messageId = openId;
    await guard(async () => {
      // #152: Alle eigenen Adressen (auch Aliase) fallen bei „Allen
      // antworten“ aus den Empfängern.
      try {
        const s = await api.sendersList();
        own.push(...(s?.senders ?? []).map((x) => x.email));
      } catch {
        // Ohne Liste: nur die Kontoadresse.
      }
      const info = await api.replyInfo(accountId, messageId);
      const intro = `${info.from || "Absender"} schrieb:`;
      const draft = replyDraft(info, messageId, own, all, intro);
      draft.fromHints = info.others.join(", ");
      showPane({ kind: "compose", accountId, draft: await signed(accountId, draft) });
    });
  }

  // Weiterleiten: Vorlage aus dem (ggf. entschlüsselten) Inhalt; Anhänge
  // holt der Kern beim Senden aus der Originalnachricht.
  async function forward() {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    const accountId = at.accountId;
    const messageId = openId;
    await guard(async () => {
      const info = await api.forwardInfo(accountId, messageId);
      const draft = forwardDraft(info, messageId);
      const v = reading?.view;
      draft.fromHints = v ? `${v.to}, ${v.cc}` : "";
      showPane({ kind: "compose", accountId, draft: await signed(accountId, draft) });
    });
  }

  // ------------------------------------------- Verschieben, Archivieren, Markieren
  const at = $derived(openAt ?? selected);
  const openRow = $derived(rows.find((m) => m.id === openId) ?? null);
  const archiveId = $derived(at ? (folders[at.accountId]?.find((f) => f.specialUse === "archive")?.id ?? null) : null);
  // Mehrfachauswahl im gemeinsamen Posteingang: Ziele nur, wenn alle
  // markierten Nachrichten im selben Konto liegen.
  const markedAccount = $derived.by(() => {
    if (!unified || marked.length < 2) return null;
    const accs = new Set(marked.map((id) => messages.find((m) => m.id === id)?.accountId));
    return accs.size === 1 ? ([...accs][0] ?? null) : null;
  });
  const moveTargets = $derived.by(() =>
    unified && marked.length > 1
      ? markedAccount
        ? (folders[markedAccount] ?? []).filter((f) => f.selectable && f.specialUse !== "inbox")
        : []
      : at
        ? (folders[at.accountId] ?? []).filter((f) => f.selectable && f.id !== at.folderId)
        : [],
  );
  let moveOpen = $state(false);

  // Labels (IMAP-Schlüsselwörter) der geöffneten Nachricht.
  let labels = $state<api.Label[]>([]);
  let labelOpen = $state(false);
  // #171: Label-Menü schließt, sobald eine andere Nachricht geöffnet wird.
  $effect(() => {
    void openId;
    void openAt;
    labelOpen = false;
  });
  let newLabel = $state("");

  async function loadLabels() {
    labels = await api.labelsList().catch(() => []);
  }

  async function toggleLabel(keyword: string) {
    const a = at;
    const row = openRow;
    if (!a || !row || openId === null) return;
    const on = !(row.labels ?? []).includes(keyword);
    acting = true;
    await guard(async () => {
      await api.setMessageLabel(a.accountId, a.folderId, [openId!], keyword, on);
      await loadMessages();
    });
    acting = false;
  }

  async function createLabel(e: SubmitEvent) {
    e.preventDefault();
    const name = newLabel.trim();
    if (!name) return;
    await guard(async () => {
      const l = await api.labelCreate(name);
      labels = [...labels, l];
      newLabel = "";
      await toggleLabel(l.keyword);
    });
  }
  let acting = $state(false);

  async function afterMove(accountId: string) {
    openId = null;
    reading = null;
    moveOpen = false;
    await loadMessages();
    await loadFolders(accountId);
  }

  async function moveOpenTo(target: number) {
    const a = at;
    if (!a || openId === null) return;
    acting = true;
    await guard(async () => {
      await api.moveMessages(a.accountId, a.folderId, [openId!], target);
      await afterMove(a.accountId);
    });
    acting = false;
  }

  // Gemeinsamer Verschiebeweg für Auswahlleiste, Ziehen und Kontextmenü
  // (nur im gewählten Ordner bzw. im gemeinsamen Posteingang, nicht in
  // Suchtreffern). `accountId` ist das Konto des Ziels.
  async function moveList(accountId: string, target: number, messageIds: number[]) {
    if (query.trim() || messageIds.length === 0) return;
    let groups: { accountId: string; folderId: number; ids: number[] }[];
    if (unified) {
      groups = groupIds(messageIds);
    } else {
      const sel = selected;
      if (!sel || sel.accountId !== accountId) return;
      if (messageIds.some((id) => !messages.some((m) => m.id === id))) return;
      groups = [{ ...sel, ids: messageIds }];
    }
    if (groups.length === 0) return;
    if (groups.some((g) => g.accountId !== accountId)) {
      error = OTHER_ACCOUNT;
      return;
    }
    if (groups.every((g) => g.folderId === target)) return;
    acting = true;
    error = "";
    await guard(async () => {
      for (const g of groups) if (g.folderId !== target) await api.moveMessages(g.accountId, g.folderId, g.ids, target);
      await focusAfter(messageIds);
      moveOpen = false;
      await loadMessages();
      await loadFolders(accountId);
    });
    acting = false;
  }

  const OTHER_ACCOUNT = "Verschieben geht nur innerhalb desselben Kontos.";

  /** Zielordner für diese Nachrichten (Kontextmenü, #192). */
  function targetsFor(ids: number[]): { targets: { id: number; label: string }[]; hint: string } {
    const groups = groupIds(ids);
    const accs = [...new Set(groups.map((g) => g.accountId))];
    if (accs.length > 1) return { targets: [], hint: OTHER_ACCOUNT };
    const sources = [...new Set(groups.map((g) => g.folderId))];
    const targets = (folders[accs[0] ?? ""] ?? [])
      .filter((f) => f.selectable && !(sources.length === 1 && sources[0] === f.id))
      .filter((f) => !unified || f.specialUse !== "inbox")
      .map((f) => ({ id: f.id, label: folderLabel(f) }));
    return { targets, hint: "" };
  }

  /** Konto, in dem diese Nachrichten liegen. */
  const accountOf = (ids: number[]) => (unified ? (groupIds(ids)[0]?.accountId ?? "") : (selected?.accountId ?? ""));

  async function archiveOpen() {
    const a = at;
    if (!a || openId === null) return;
    acting = true;
    await guard(async () => {
      await api.archiveMessages(a.accountId, a.folderId, [openId!]);
      await afterMove(a.accountId);
    });
    acting = false;
  }

  async function toggleFlag(flag: "flagged" | "seen") {
    const a = at;
    const row = openRow;
    if (!a || !row) return;
    const on = flag === "flagged" ? !row.flagged : !row.seen;
    acting = true;
    await guard(async () => {
      await api.setMessageFlag(a.accountId, a.folderId, [row.id], flag, on);
      if (flag === "seen" && !on) keepUnread = row.id;
      const patch = <T extends { id: number }>(m: T): T => (m.id === row.id ? { ...m, [flag]: on } : m);
      messages = messages.map(patch);
      hits = hits.map(patch);
      await loadFolders(a.accountId);
    });
    acting = false;
  }

  // Kontextmenü der Liste: gelesen/ungelesen für eine oder mehrere
  // Nachrichten (Suchtreffer je Konto und Ordner). Lokal erst nach Erfolg.
  async function setSeen(ids: number[], on: boolean) {
    const groups = new Map(groupIds(ids).map((g) => [`${g.accountId}/${g.folderId}`, g]));
    if (groups.size === 0) return;
    acting = true;
    await guard(async () => {
      for (const g of groups.values()) {
        await api.setMessageFlag(g.accountId, g.folderId, g.ids, "seen", on);
        const patch = <T extends { id: number }>(m: T): T => (g.ids.includes(m.id) ? { ...m, seen: on } : m);
        messages = messages.map(patch);
        hits = hits.map(patch);
      }
      // Wie beim Knopf: von Hand ungelesen bleibt ungelesen.
      if (!on && openId !== null && ids.includes(openId)) keepUnread = openId;
      for (const accountId of new Set([...groups.values()].map((g) => g.accountId))) await loadFolders(accountId);
    });
    acting = false;
  }

  // Kontextmenü der Liste (#169): markieren bzw. Markierung entfernen für
  // eine oder mehrere Nachrichten. Lokal erst nach Erfolg.
  async function setFlagged(ids: number[], on: boolean) {
    const groups = new Map(groupIds(ids).map((g) => [`${g.accountId}/${g.folderId}`, g]));
    if (groups.size === 0) return;
    acting = true;
    await guard(async () => {
      for (const g of groups.values()) {
        await api.setMessageFlag(g.accountId, g.folderId, g.ids, "flagged", on);
        const patch = <T extends { id: number }>(m: T): T => (g.ids.includes(m.id) ? { ...m, flagged: on } : m);
        messages = messages.map(patch);
        hits = hits.map(patch);
      }
    });
    acting = false;
  }

  async function loadAccounts() {
    accounts = await api.listAccounts();
    for (const a of accounts) await loadFolders(a.id);
    // #193: Entwürfe/Postausgang (`special`) sind ebenfalls eine Wahl des
    // Nutzers; sonst schließt der nächste Abgleich das Schreibfenster.
    if (selected || special) return;
    // Zuletzt gewählte Nachricht aus dem Tresor wiederherstellen.
    const saved = await api.uiSelectionGet().catch(() => null);
    if (selected || unified || special) return; // Nutzer hat inzwischen selbst gewählt
    if (saved?.unified && accounts.length >= 2) {
      await selectUnified(false);
      const m = saved.messageId !== null ? messages.find((x) => x.id === saved.messageId && x.accountId === saved.accountId) : undefined;
      if (m) await open(m);
      return;
    }
    if (saved && folders[saved.accountId]?.some((f) => f.id === saved.folderId)) {
      await selectFolder(saved.accountId, saved.folderId, false);
      const m = saved.messageId !== null ? messages.find((x) => x.id === saved.messageId) : undefined;
      if (m) await open(m);
      return;
    }
    const first = accounts[0];
    if (first) {
      const inbox = folders[first.id]?.find((f) => f.specialUse === "inbox");
      if (inbox) await selectFolder(first.id, inbox.id);
    }
  }

  async function loadFolders(accountId: string) {
    folders[accountId] = await api.listFolders(accountId);
  }

  function remember() {
    if (unified) {
      const first = accounts[0];
      const inbox = first ? folders[first.id]?.find((f) => f.specialUse === "inbox") : undefined;
      const loc = openAt ?? (first && inbox ? { accountId: first.id, folderId: inbox.id } : null);
      if (!loc) return;
      void api.uiSelectionSet({ ...loc, messageId: openId, unified: true }).catch(() => {});
      return;
    }
    const at = openAt ?? selected;
    if (!at) return;
    void api.uiSelectionSet({ ...at, messageId: openId }).catch(() => {});
  }

  let listRef = $state<MessageList | null>(null);

  // Nach erfolgreichem Senden: zurück in den Posteingang des Kontos, Fokus
  // auf die Nachrichtenliste. (Schlägt das Senden fehl, ruft das
  // Schreibfenster `onDone` nicht auf und bleibt mit Meldung offen.)
  async function afterSent(accountId: string) {
    const inbox = folders[accountId]?.find((f) => f.specialUse === "inbox");
    if (inbox) await guard(() => selectFolder(accountId, inbox.id));
    else pane = { kind: "read" };
    await tick();
    listRef?.focusList();
  }

  async function selectUnified(save = true) {
    pane = { kind: "read" };
    special = null;
    selected = null;
    unified = true;
    openId = null;
    openAt = null;
    reading = null;
    query = "";
    scope = "all";
    marked = [];
    confirmMany = false;
    await loadMessages();
    if (save) remember();
  }

  async function selectFolder(accountId: string, folderId: number, save = true) {
    pane = { kind: "read" };
    special = null;
    unified = false;
    selected = { accountId, folderId };
    openId = null;
    openAt = null;
    reading = null;
    query = "";
    marked = [];
    confirmMany = false;
    await loadMessages();
    if (save) remember();
  }

  // Nachladen (#148): zuerst 200, beim Scrollen je 20 weitere. Neuladen
  // (Abgleich, Aktionen) behält die geladene Anzahl derselben Ansicht.
  const PAGE_FIRST = 200;
  const PAGE_MORE = 20;
  /** Höchstzahl je Abruf im Kern (`store::MAX_PAGE`). */
  const PAGE_MAX = 500;
  let hasMore = $state(false);
  let loadingMore = $state(false);
  let loadedFor = $state("");
  // #197: Ladeanzeige. Nur beim Wechsel der Ansicht (und beim Start), nicht
  // beim Neuladen derselben Ansicht durch Abgleich oder Aktionen.
  let booting = $state(true);
  let failedFor = $state<string | null>(null);
  const listLoading = $derived.by(() => {
    const key = viewKey();
    if (key === "") return booting && !special;
    return key !== loadedFor && key !== failedFor;
  });
  let readFailed = $state<number | null>(null);
  const viewKey = () => (unified ? "u" : selected ? `${selected.accountId}:${selected.folderId}` : "");
  // Erste Seite mit den Standardwerten der API (0, 200) wie bisher.
  const fetchPage = (offset: number, limit: number): Promise<ListRow[]> => {
    const first = offset === 0 && limit === PAGE_FIRST;
    if (unified) return first ? api.listUnifiedInbox() : api.listUnifiedInbox(offset, limit);
    if (!selected) return Promise.resolve([]);
    return first
      ? api.listMessages(selected.accountId, selected.folderId)
      : api.listMessages(selected.accountId, selected.folderId, offset, limit);
  };

  async function loadMessages() {
    const key = viewKey();
    if (!key) return;
    const want = key === loadedFor ? Math.max(PAGE_FIRST, messages.length) : PAGE_FIRST;
    const out: ListRow[] = [];
    let full = true;
    try {
      while (out.length < want) {
        const n = Math.min(PAGE_MAX, want - out.length);
        const page = await fetchPage(out.length, n);
        if (viewKey() !== key) return;
        out.push(...page);
        if (page.length < n) {
          full = false;
          break;
        }
      }
    } catch (e) {
      if (viewKey() === key) failedFor = key;
      throw e;
    }
    failedFor = null;
    messages = out;
    hasMore = full;
    loadedFor = key;
  }

  async function loadMore() {
    const key = viewKey();
    if (!hasMore || loadingMore || !key || key !== loadedFor || query.trim() || special) return;
    loadingMore = true;
    try {
      const page = await fetchPage(messages.length, PAGE_MORE);
      if (viewKey() !== key) return;
      const known = new Set(messages.map((m) => m.id));
      messages = [...messages, ...page.filter((m) => !known.has(m.id))];
      hasMore = page.length === PAGE_MORE;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      loadingMore = false;
    }
  }

  function selectPlace(p: Place) {
    if (p.kind === "unified") {
      void guard(() => selectUnified());
      return;
    }
    if (p.kind === "folder") {
      void guard(() => selectFolder(p.accountId, p.folderId));
      // Gesendet und Papierkorb beim Öffnen auffrischen.
      const f = folders[p.accountId]?.find((x) => x.id === p.folderId);
      if (f && (f.specialUse === "sent" || f.specialUse === "trash")) void api.syncSoon(p.accountId).catch(() => {});
    } else {
      // Liste zeigt Postausgang bzw. lokale Entwürfe; nichts Altes stehen lassen.
      unified = false;
      special = { kind: p.kind, accountId: p.accountId };
      pane = { kind: "read" };
      openId = null;
      openAt = null;
      reading = null;
      query = "";
      if (p.kind === "outbox") void api.syncSoon(p.accountId).catch(() => {});
    }
  }

  // Löschen: in den Papierkorb ohne Rückfrage (wiederherstellbar); im
  // Papierkorb oder ohne Papierkorb endgültig, nur nach Bestätigung.
  let confirmDelete = $state(false);
  let deleting = $state(false);
  const permanentHere = $derived.by(() => {
    const at = openAt ?? selected;
    if (!at) return false;
    const fs = folders[at.accountId] ?? [];
    const cur = fs.find((f) => f.id === at.folderId);
    return cur?.specialUse === "trash" || !fs.some((f) => f.specialUse === "trash" && f.selectable);
  });

  async function removeOpen() {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    if (permanentHere && !confirmDelete) {
      confirmDelete = true;
      return;
    }
    const { accountId, folderId } = at;
    const id = openId;
    // Feature 46: danach die nächste Nachricht wählen.
    const next = listRef?.nextAfter([id]) ?? null;
    deleting = true;
    error = "";
    try {
      await api.deleteMessages(accountId, folderId, [id], permanentHere);
      messages = messages.filter((m) => m.id !== id);
      hits = hits.filter((m) => m.id !== id);
      openId = null;
      reading = null;
      remember();
      await selectAfter(next);
      await loadFolders(accountId);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      deleting = false;
      confirmDelete = false;
    }
  }

  // Mehrfachauswahl in der Ordneransicht (MessageList): Entf, Sammelaktionen.
  let marked = $state<number[]>([]);
  let confirmMany = $state(false);

  /** Feature 46: Nach dem Entfernen die nächste Nachricht (in
   *  Anzeigereihenfolge) wählen, öffnen, fokussieren und sichtbar machen. */
  async function focusAfter(ids: number[], next = listRef?.nextAfter(ids) ?? null) {
    messages = messages.filter((m) => !ids.includes(m.id));
    hits = hits.filter((m) => !ids.includes(m.id));
    marked = [];
    if (openId !== null && ids.includes(openId)) {
      openId = null;
      reading = null;
      remember();
    }
    await selectAfter(next);
  }

  async function selectAfter(next: number | null) {
    await tick();
    const row = next === null ? undefined : rows.find((m) => m.id === next);
    if (!row) {
      listRef?.focusList();
      return;
    }
    const opening = open(row);
    await tick();
    const el = document.querySelector<HTMLElement>(`[role="option"][data-id="${row.id}"], [role="treeitem"][data-id="${row.id}"]`);
    el?.focus();
    el?.scrollIntoView?.({ block: "nearest" });
    await opening;
  }

  /** Löschen wäre endgültig (Papierkorb selbst oder Konto ohne Papierkorb). */
  function permanentAt(loc: { accountId: string; folderId: number }): boolean {
    const fs = folders[loc.accountId] ?? [];
    const cur = fs.find((f) => f.id === loc.folderId);
    return cur?.specialUse === "trash" || !fs.some((f) => f.specialUse === "trash" && f.selectable);
  }

  async function removeIds(ids: number[]) {
    if (ids.length === 1 && ids[0] === openId) return removeOpen();
    if (unified && !query.trim()) {
      const groups = groupIds(ids);
      if (groups.length === 0) return;
      const permanent = groups.some(permanentAt);
      if (permanent && !confirmMany) {
        marked = ids;
        confirmMany = true;
        return;
      }
      const next = listRef?.nextAfter(ids) ?? null;
      deleting = true;
      error = "";
      try {
        for (const g of groups) await api.deleteMessages(g.accountId, g.folderId, g.ids, permanentAt(g));
        await focusAfter(ids, next);
        for (const g of groups) await loadFolders(g.accountId);
      } catch (e) {
        error = api.errorText(e);
        await loadMessages().catch(() => {});
      } finally {
        deleting = false;
        confirmMany = false;
      }
      return;
    }
    const sel = selected;
    if (!sel || ids.length === 0 || query.trim()) return;
    if (permanentHere && !confirmMany) {
      marked = ids;
      confirmMany = true;
      return;
    }
    const next = listRef?.nextAfter(ids) ?? null;
    deleting = true;
    error = "";
    try {
      await api.deleteMessages(sel.accountId, sel.folderId, ids, permanentHere);
      await focusAfter(ids, next);
      await loadFolders(sel.accountId);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      deleting = false;
      confirmMany = false;
    }
  }

  async function moveIds(target: number) {
    await moveList(accountOf(marked), target, marked);
  }

  async function open(m: ListRow | api.SearchHit) {
    const at = "accountId" in m && "folderId" in m ? { accountId: m.accountId, folderId: m.folderId } : selected;
    if (!at) return;
    // Erneutes Klicken auf den Entwurf, der gerade bearbeitet wird.
    if (pane.kind === "compose" && editingMessage === m.id && openId === m.id) return;
    editRequest++;
    pane = { kind: "read" };
    confirmDelete = false;
    moveOpen = false;
    if (keepUnread !== m.id) keepUnread = null;
    openAt = at;
    openId = m.id;
    reading = null;
    remember();
    if (prefs.readerCollapsed) return; // Auswahl merken, Inhalt erst beim Aufklappen laden
    await loadOpen();
  }

  async function loadOpen() {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    const id = openId;
    reactions = null;
    readFailed = null;
    try {
      const r = await api.readMessage(at.accountId, id);
      if (openId === id) reading = r;
    } catch (e) {
      if (openId === id) readFailed = id;
      error = api.errorText(e);
    }
    await loadReactions();
  }

  // Reaktionen (#165) der geöffneten Nachricht. Fehler sind hier nicht
  // wichtig genug für eine Meldung; die Nachricht bleibt lesbar.
  let reactions = $state<api.Reactions | null>(null);
  async function loadReactions() {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    const id = openId;
    try {
      const r = await api.messageReactions(at.accountId, id);
      if (openId === id) reactions = r;
    } catch {
      if (openId === id) reactions = null;
    }
  }
  async function react(emoji: string) {
    const at = openAt ?? selected;
    if (!at || openId === null) return;
    await api.reactToMessage(at.accountId, openId, emoji);
    await loadReactions();
  }

  function toggleReader() {
    prefs.toggleReader();
    if (!prefs.readerCollapsed && openId !== null && !reading) void loadOpen();
  }

  async function sync(accountId: string) {
    error = "";
    try {
      await api.syncAccount(accountId);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  /** Kontextmenü „Ordner abgleichen“ (Fortschritt über das Abgleich-Ereignis). */
  async function syncOneFolder(accountId: string, folderId: number) {
    error = "";
    try {
      await api.syncFolder(accountId, folderId);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  /** Kontextmenü „Alle als gelesen markieren“ (`null`: alle Posteingänge). */
  async function markAllRead(target: { accountId: string; folderId: number } | null) {
    const targets = target
      ? [target]
      : accounts.flatMap((a) =>
          (folders[a.id] ?? []).filter((f) => f.specialUse === "inbox" && f.unread > 0).map((f) => ({ accountId: a.id, folderId: f.id })),
        );
    await guard(async () => {
      for (const t of targets) await api.markFolderRead(t.accountId, t.folderId);
      const shown = (m: { accountId?: string; folderId?: number }) =>
        unified
          ? targets.some((t) => t.accountId === m.accountId && t.folderId === m.folderId)
          : !!selected && targets.some((t) => t.accountId === selected!.accountId && t.folderId === selected!.folderId);
      messages = messages.map((m) => (shown(m) ? { ...m, seen: true } : m));
      for (const a of new Set(targets.map((t) => t.accountId))) await loadFolders(a);
    });
  }

  async function guard(f: () => Promise<void>) {
    try {
      await f();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  // Tastenkürzel: Strg/⌘ + Umschalt + M blendet den Lesebereich ein/aus.
  function shortcut(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === "m") {
      e.preventDefault();
      toggleReader();
    }
  }

  onMount(() => {
    void loadHtmlDefault();
    void loadFlagColor();
    void guard(async () => {
      try {
        await loadExtras();
        await loadAccounts();
      } finally {
        booting = false;
      }
      await loadLabels();
      composeReady = true;
    });
    const unlisten = api.onSync((e) => {
      const next = new Set(syncing);
      if (e.state === "running") next.add(e.accountId);
      else next.delete(e.accountId);
      syncing = next;
      if (e.state === "error" && e.message) {
        const name = accounts.find((a) => a.id === e.accountId)?.name ?? "Konto";
        error = `${name}: ${e.message}`;
        if (api.needsPassword(e.message) && askPassword === null) askPassword = e.accountId;
      }
      if (e.state === "done") void loadSyncInfo();
      // Reaktionen (#165): neue eingegangen oder eigene angenommen (der
      // Versand stößt einen Abgleich an, nachdem die Annahme vermerkt ist).
      if (e.state === "done" && (openAt ?? selected)?.accountId === e.accountId) void loadReactions();
      if (e.state === "done") {
        void guard(async () => {
          await loadFolders(e.accountId);
          if (unified) await loadMessages();
          else if (!selected) await loadAccounts();
          else if (selected.accountId === e.accountId) await loadMessages();
          if (query.trim()) searchTick++;
        });
      }
    });
    void loadSyncInfo();
    // Konten in den Einstellungen geändert oder umsortiert (#150).
    const accountsChanged = () =>
      void guard(async () => {
        const next = await api.listAccounts();
        for (const a of next) if (!folders[a.id]) await loadFolders(a.id);
        accounts = next;
      });
    window.addEventListener(api.ACCOUNTS_CHANGED, accountsChanged);
    return () => {
      window.removeEventListener(api.ACCOUNTS_CHANGED, accountsChanged);
      dwell.cancel();
      void unlisten.then((f) => f());
    };
  });
</script>

<svelte:window onkeydown={shortcut} onblur={() => dwell.pause()} onfocus={() => dwell.resume()} />

<div class="mailbox" class:collapsed={prefs.readerCollapsed} style:--col-list={`${prefs.listWidth}px`}>
  <Sidebar
    {accounts}
    {folders}
    {current}
    {syncing}
    onselect={selectPlace}
    onsync={sync}
    oncompose={compose}
    {onsettings}
    {onlock}
    mode="mail"
    {onmode}
    {lastSync}
    droptargets={!query.trim()}
    {favorites}
    {showUnified}
    accountColors={showUnified ? accountColors : {}}
    onfavorites={(list) => void saveFavorites(list)}
    onsyncfolder={(a, f) => void syncOneFolder(a, f)}
    onmarkread={(t) => void markAllRead(t)}
    oncreatefolder={async (accountId, parentId, name) => {
      const id = await api.createFolder(accountId, parentId, name);
      await loadFolders(accountId);
      return id;
    }}
    onrenamefolder={async (accountId, folderId, name) => {
      await api.renameFolder(accountId, folderId, name);
      await loadFolders(accountId);
    }}
    ondeletecheck={(accountId, folderId) => api.folderDeleteCheck(accountId, folderId)}
    ondeletefolder={async (accountId, folderId, confirmed) => {
      await api.deleteFolder(accountId, folderId, confirmed);
      await loadFolders(accountId);
      favorites = await safe(() => api.favoritesGet(), favorites);
      // War der gelöschte Ordner gewählt: zum Posteingang des Kontos.
      if (selected?.accountId === accountId && selected.folderId === folderId) {
        const inbox = folders[accountId]?.find((f) => f.specialUse === "inbox");
        if (inbox) await guard(() => selectFolder(accountId, inbox.id));
      }
    }}
  />

  {#snippet chipsBar()}
    <div class="chips" role="toolbar" aria-label="Filter nach Konto" data-testid="konto-filter">
      <button type="button" class="chip" aria-pressed={chip === "all"} onclick={() => (chip = "all")}>
        Alle{#if unifiedUnread > 0}<span class="n">{unifiedUnread}</span>{/if}
      </button>
      {#each accounts as a (a.id)}
        {@const n = (folders[a.id] ?? []).filter((f) => f.specialUse === "inbox").reduce((x, f) => x + f.unread, 0)}
        <button type="button" class="chip" aria-pressed={chip === a.id} onclick={() => (chip = chip === a.id ? "all" : a.id)} data-testid="konto-chip">
          <span class="cdot" style:--acc={accountColors[a.id]} aria-hidden="true"></span>{a.name}{#if n > 0}<span class="n" aria-label={`${n} ungelesen`}>{n}</span>{/if}
        </button>
      {/each}
      <label class="unreadonly"><input type="checkbox" bind:checked={unreadOnly} data-testid="nur-ungelesen" /> Ungelesen</label>
    </div>
  {/snippet}

  {#snippet specialBody()}
    {#if special?.kind === "outbox"}
      {#key special.accountId}
        <Outbox accountId={special.accountId} onpassword={() => (askPassword = special!.accountId)} />
      {/key}
    {:else if special?.kind === "drafts"}
      {#key special.accountId}
        <Drafts
          accountId={special.accountId}
          onOpen={(d) => openStoredDraft(special!.accountId, d)}
        />
      {/key}
    {/if}
  {/snippet}

  <MessageList
    bind:this={listRef}
    {labels}
    title={listTitle}
    subtitle={listSubtitle}
    body={special ? specialBody : undefined}
    messages={special || (listLoading && !query.trim()) ? [] : rows}
    hasMore={!special && !query.trim() && !listLoading && hasMore}
    loading={!special && listLoading}
    {loadingMore}
    onloadmore={() => void loadMore()}
    threads={special || query.trim() ? null : threadMap}
    expandAll={conversation.expanded}
    filterbar={unified && !special ? chipsBar : undefined}
    accent={unified && !special ? (m: ListRow) => {
      const id = (m as { accountId?: string }).accountId;
      return id ? { color: accountColors[id] ?? "var(--accent)", name: accountName(id) } : null;
    } : undefined}
    selectedId={openId}
    bind:marked
    ondelete={(ids) => void removeIds(ids)}
    ondropto={(accountId, target, ids) => void moveList(accountId, target, ids)}
    moveTargetsFor={special ? undefined : targetsFor}
    onmove={special ? undefined : (ids, target) => void moveList(accountOf(ids), target, ids)}
    onseen={(ids, on) => void setSeen(ids, on)}
    onflag={(ids, on) => void setFlagged(ids, on)}
    onedit={inDrafts ? (id) => void editDraft(id) : undefined}
    readerCollapsed={prefs.readerCollapsed}
    onopen={(m) => void open(m)}
    ontogglereader={toggleReader}
    bind:query
    bind:scope
    {searching}
    {pending}
    {searchError}
    {serverTarget}
    {serverInfo}
    onserversearch={() => void runServerSearch()}
  />

  {#if !prefs.readerCollapsed}
    <Splitter
      value={prefs.listWidth}
      min={LIST_MIN}
      max={LIST_MAX}
      defaultValue={LIST_DEFAULT}
      onchange={(w, commit) => prefs.setListWidth(w, commit)}
    />

    <section class="reader" aria-label="Lesebereich">
      <div class="toolbar" role="toolbar" aria-label="Nachricht" data-tauri-drag-region>
        <button type="button" class="iconbtn" aria-label="Antworten" title="Antworten" disabled={!reading || reading.state !== "ok" || pane.kind !== "read"} onclick={() => reply(false)}>
          <Icon name="reply" />
        </button>
        <button type="button" class="iconbtn" aria-label="Allen antworten" title="Allen antworten" disabled={!reading || reading.state !== "ok" || pane.kind !== "read"} onclick={() => reply(true)}>
          <Icon name="replyAll" />
        </button>
        <button type="button" class="iconbtn" aria-label="Weiterleiten" title="Weiterleiten" disabled={!reading || reading.state !== "ok" || pane.kind !== "read"} onclick={forward}>
          <Icon name="forward" />
        </button>
        <span class="sep" role="separator"></span>
        <button
          type="button"
          class="iconbtn"
          aria-label="Archivieren"
          title={archiveId === null ? "Archivieren – dieses Konto hat keinen Archivordner" : "Archivieren"}
          disabled={acting || openId === null || !reading || pane.kind !== "read" || archiveId === null || at?.folderId === archiveId}
          onclick={archiveOpen}
          data-testid="archivieren"
        >
          <Icon name="archive" />
        </button>
        <button
          type="button"
          class="iconbtn"
          class:danger={confirmDelete || confirmMany}
          onclick={() => (marked.length > 1 ? removeIds(marked) : removeOpen())}
          disabled={deleting || (marked.length > 1 ? pane.kind !== "read" : openId === null || !reading || pane.kind !== "read")}
          title={permanentHere ? "Endgültig löschen" : "In den Papierkorb"}
          data-testid="loeschen"
        >
          <Icon name="trash" />
          <span class="sr-only">
            {#if deleting}
              Wird gelöscht …
            {:else if permanentHere}
              {confirmDelete ? "Endgültig löschen bestätigen" : "Endgültig löschen …"}
            {:else}
              In den Papierkorb
            {/if}
          </span>
        </button>
        <span class="movewrap">
          <button
            type="button"
            class="iconbtn"
            aria-label="Verschieben …"
            title="In Ordner verschieben"
            aria-haspopup="listbox"
            aria-expanded={moveOpen}
            disabled={acting || (marked.length > 1 ? false : openId === null || !reading) || pane.kind !== "read" || moveTargets.length === 0}
            onclick={() => (moveOpen = !moveOpen)}
            data-testid="verschieben"
          >
            <Icon name="folder" />
          </button>
          {#if moveOpen}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <ul class="movelist menu" role="listbox" aria-label="Zielordner" tabindex="-1" onkeydown={(e) => { if (e.key === "Escape") { e.preventDefault(); moveOpen = false; } }}>
              {#each moveTargets as f (f.id)}
                <li role="option" aria-selected="false">
                  <button type="button" onclick={() => (marked.length > 1 ? moveIds(f.id) : moveOpenTo(f.id))} data-testid="ziel-ordner">{folderLabel(f)}</button>
                </li>
              {/each}
            </ul>
          {/if}
        </span>
        <span class="movewrap">
          <button
            type="button"
            class="iconbtn"
            aria-label="Labels …"
            title="Labels"
            aria-haspopup="true"
            aria-expanded={labelOpen}
            disabled={acting || !openRow || pane.kind !== "read"}
            onclick={() => { labelOpen = !labelOpen; moveOpen = false; }}
            data-testid="labels"
          >
            <Icon name="tag" />
          </button>
          {#if labelOpen && openRow}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <div class="movelist menu labelmenu" role="group" aria-label="Labels" tabindex="-1" onkeydown={(e) => { if (e.key === "Escape") { e.preventDefault(); labelOpen = false; } }}>
              {#each labels as l (l.keyword)}
                <label class="labelitem">
                  <input type="checkbox" checked={(openRow.labels ?? []).includes(l.keyword)} disabled={acting} onchange={() => toggleLabel(l.keyword)} data-testid="label-option" />
                  {#if labelColor(l)}<span class="ldot" style:--cal-color={labelColor(l)} aria-hidden="true"></span>{/if}
                  {l.name}
                </label>
              {/each}
              {#if labels.length === 0}<p class="hint">Noch keine Labels.</p>{/if}
              <form class="newlabel" onsubmit={createLabel}>
                <input bind:value={newLabel} maxlength="40" placeholder="Neues Label" aria-label="Neues Label" data-testid="label-neu" />
                <button type="submit" class="small" disabled={acting || !newLabel.trim()}>Anlegen</button>
              </form>
            </div>
          {/if}
        </span>
        <button
          type="button"
          class="iconbtn"
          aria-label="Markieren"
          aria-pressed={openRow?.flagged ?? false}
          title={openRow?.flagged ? "Markierung entfernen" : "Markieren"}
          disabled={acting || !openRow || pane.kind !== "read"}
          onclick={() => toggleFlag("flagged")}
          data-testid="markieren"
        >
          <Icon name="flag" />
        </button>
        <button
          type="button"
          class="iconbtn"
          aria-label={openRow && !openRow.seen ? "Als gelesen markieren" : "Als ungelesen markieren"}
          title={openRow && !openRow.seen ? "Als gelesen markieren" : "Als ungelesen markieren"}
          disabled={acting || !openRow || pane.kind !== "read"}
          onclick={() => toggleFlag("seen")}
          data-testid="ungelesen"
        >
          <Icon name="unread" />
        </button>
        <!-- #171: Reagieren oben in der Leiste (vorher unter dem Betreff) -->
        <ReaktionWahl
          allowed={!!reactions?.allowed && !reading?.crypto?.decryptError}
          mine={reactions?.items.find((r) => r.own)?.emoji ?? null}
          disabled={acting || !openRow || pane.kind !== "read" || !reading}
          onReact={openId !== null ? react : undefined}
        />
        <span class="grow"></span>
        <button
          type="button"
          class="iconbtn"
          aria-pressed="true"
          aria-label="Lesebereich ausblenden"
          title="Lesebereich ausblenden (Strg/⌘ + Umschalt + M)"
          onclick={toggleReader}
          data-testid="lesebereich-umschalten"
        >
          <Icon name="pane" />
        </button>
      </div>

      <div class="content" class:reading={pane.kind !== "compose" && !!reading && marked.length <= 1}>
        {#if error}<p class="error" role="alert">{error}</p>{/if}
        {#if confirmMany}
          <div class="confirm" role="alertdialog" aria-label="Endgültig löschen">
            <span data-testid="loeschen-hinweis-mehrere">{marked.length} Nachrichten werden auf dem Server unwiderruflich entfernt.</span>
            <button type="button" class="small danger" onclick={() => removeIds(marked)} disabled={deleting}>Endgültig löschen</button>
            <button type="button" class="small secondary" onclick={() => (confirmMany = false)}>Abbrechen</button>
          </div>
        {/if}
        {#if marked.length > 1 && pane.kind === "read"}
          <div class="bulk" data-testid="mehrfachauswahl">
            <Icon name="mail" />
            <p><b>{marked.length} Nachrichten ausgewählt</b></p>
            <div class="bulkactions">
              <button type="button" class="danger" onclick={() => removeIds(marked)} disabled={deleting} data-testid="mehrere-loeschen">
                {permanentHere ? `${marked.length} endgültig löschen …` : `${marked.length} löschen`}
              </button>
              {#if moveTargets.length > 0}
                <label for="mehrere-ziel">{marked.length} verschieben nach</label>
                <select id="mehrere-ziel" onchange={(e) => { const v = Number(e.currentTarget.value); if (v) void moveIds(v); }} disabled={acting} data-testid="mehrere-verschieben">
                  <option value="">Ordner wählen …</option>
                  {#each moveTargets as f (f.id)}<option value={f.id}>{folderLabel(f)}</option>{/each}
                </select>
              {/if}
              <button type="button" class="secondary" onclick={() => { marked = []; confirmMany = false; }}>Auswahl aufheben</button>
            </div>
            <p class="hint">Umschalt: Bereich · Strg/⌘: einzeln · Strg/⌘+A: alle · Esc: aufheben · Entf: löschen</p>
          </div>
        {:else}
        {#if confirmDelete}
          <div class="confirm" role="alertdialog" aria-label="Endgültig löschen">
            <span data-testid="loeschen-hinweis">Die Nachricht wird auf dem Server unwiderruflich entfernt.</span>
            <button type="button" class="small danger" onclick={removeOpen} disabled={deleting}>Endgültig löschen</button>
            <button type="button" class="small secondary" onclick={() => (confirmDelete = false)}>Abbrechen</button>
          </div>
        {/if}
        {#if pane.kind === "compose"}
          {#key pane}
            <Compose
              accountId={pane.accountId}
              initial={pane.draft}
              onDone={() => void afterSent((pane as { accountId: string }).accountId)}
              onCancel={() => (pane = { kind: "read" })}
              onSaved={() => void afterDraftSaved()}
            />
          {/key}
        {:else if reading}
          {#if unified && openAt}
            {@const acc = accounts.find((x) => x.id === openAt!.accountId)}
            {#if acc}
              <p class="via" data-testid="empfangen-ueber">
                <span class="cdot" style:--acc={accountColors[acc.id]} aria-hidden="true"></span>
                Empfangen über <b>{acc.name}</b> · {acc.email}
              </p>
            {/if}
          {/if}
          {#if inDrafts && openId !== null}
            <p class="draftedit">
              <button type="button" class="secondary small" onclick={() => void editDraft(openId!)} data-testid="entwurf-bearbeiten">
                <Icon name="compose" size="s" />Entwurf bearbeiten
              </button>
            </p>
          {/if}
          <MessageView
            result={reading}
            onExport={at && openId !== null
              ? (index) => api.exportAttachment(at!.accountId, openId!, index)
              : undefined}
            onOpen={at && openId !== null
              ? (index) => api.openAttachment(at!.accountId, openId!, index)
              : undefined}
            answered={openRow?.answered ?? false}
            forwarded={openRow?.forwarded ?? false}
            {reactions}
            onSaveContact={(name, email) => (saveContact = { name, email })}
            onImportCalendar={at && openId !== null
              ? (index) => (importIcs = { accountId: at!.accountId, messageId: openId!, index })
              : undefined}
            onHtml={at && openId !== null
              ? (loadImages) => api.htmlView(at!.accountId, openId!, loadImages)
              : undefined}
            onOpenLink={(token, number) => api.openLink(token, number)}
            htmlDefault={htmlDefault.on}
            labels={(openRow?.labels ?? []).map((k) => {
              const l = labels.find((x) => x.keyword === k);
              return { keyword: k, name: labelName(k, labels), color: labelColor(l) };
            })}
            onRemoveLabel={(keyword) => void toggleLabel(keyword)}
            onAutocryptImport={at && openId !== null
              ? async () => void (await api.autocryptImport(at!.accountId, openId!))
              : undefined}
            onWriteTo={(address) => {
              const acc = at?.accountId ?? accounts[0]?.id;
              if (acc) void signed(acc, { ...emptyDraft(), to: address }).then((draft) => showPane({ kind: "compose", accountId: acc, draft }));
            }}
          />
        {:else if openId !== null && readFailed === openId}
          <div class="readfail" role="alert" data-testid="nachricht-fehler">
            <p class="hint">Die Nachricht konnte nicht geladen werden.</p>
            <button type="button" class="small secondary" onclick={() => void loadOpen()}>Erneut versuchen</button>
          </div>
        {:else if openId !== null || (booting && !special)}
          <Loading text="Nachricht wird geladen …" testid="nachricht-laedt" />
        {:else}
          <p class="hint empty">Keine Nachricht ausgewählt.</p>
        {/if}
        {/if}
      </div>
    </section>
  {/if}
</div>

{#if saveContact}
  <SaveContact name={saveContact.name} email={saveContact.email} onclose={() => (saveContact = null)} />
{/if}
{#if importIcs}
  <IcsImport
    accountId={importIcs.accountId}
    messageId={importIcs.messageId}
    index={importIcs.index}
    onclose={() => (importIcs = null)}
  />
{/if}

{#if askPassword}
  {@const acc = accounts.find((a) => a.id === askPassword)}
  {#if acc}
    <PasswordPrompt
      account={acc}
      onclose={(saved) => {
        const id = askPassword;
        askPassword = null;
        if (saved && id) void sync(id);
      }}
    />
  {/if}
{/if}

<style>
  .readfail {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-6) var(--sp-4);
  }
  .readfail .hint {
    margin: 0;
  }
  .draftedit {
    margin: 0 0 var(--sp-2);
  }
  .labelitem .ldot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  .mailbox {
    display: grid;
    grid-template-columns: var(--col-sidebar) var(--col-list) auto minmax(0, 1fr);
    /* Zeile nie höher als das Fenster: Inhalt (z. B. HTML-Rahmen) scrollt
     * in seiner Spalte, nicht die ganze App. */
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
    min-height: 0;
    background: var(--bg-content);
  }
  .mailbox.collapsed {
    grid-template-columns: var(--col-sidebar) minmax(0, 1fr);
  }
  .reader {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .toolbar {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 var(--sp-3);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  .sep {
    width: 1px;
    height: 18px;
    background: var(--line);
    margin: 0 6px;
  }
  .grow {
    flex: 1;
  }
  .iconbtn.danger {
    color: var(--danger);
  }
  .content {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: var(--sp-5) var(--sp-6);
  }
  /* Feature 43: Beim Lesen scrollt nur der Nachrichteninhalt. */
  .content.reading {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .empty {
    text-align: center;
    margin-top: var(--sp-6);
  }
  .confirm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-4);
    padding: var(--sp-2) var(--sp-3);
    border-left: 3px solid var(--danger);
    background: var(--danger-bg);
    border-radius: 0 var(--radius-s) var(--radius-s) 0;
  }
  .movewrap {
    position: relative;
    display: inline-flex;
  }
  /* Aussehen aus .menu (app.css); hier nur Lage und Größe. */
  .movelist {
    position: absolute;
    top: 100%;
    left: 0;
    z-index: 15;
    min-width: 200px;
    max-height: 320px;
    overflow: auto;
  }
  .labelmenu {
    min-width: 220px;
    display: grid;
    gap: 2px;
  }
  .labelitem {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 4px 10px;
    border-radius: 5px;
    color: var(--text);
    font-size: var(--fs-base);
  }
  .labelitem:hover {
    background: var(--bg-hover);
  }
  .newlabel {
    display: flex;
    gap: var(--sp-1);
    padding: var(--sp-1) 6px 2px;
    border-top: 1px solid var(--line);
    margin-top: 2px;
  }
  .newlabel input {
    flex: 1;
    min-width: 0;
  }
  .movelist li > button {
    all: unset;
    box-sizing: border-box;
    display: block;
    width: 100%;
    padding: 4px 10px;
    border-radius: 5px;
    cursor: pointer;
    color: var(--text);
  }
  .movelist li > button:hover,
  .movelist li > button:focus-visible {
    background: var(--sel-bg);
    color: var(--on-accent);
    outline: none;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: var(--sp-2) var(--sp-4) var(--sp-2);
    border-bottom: 1px solid var(--line);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 0;
    height: 24px;
    padding: 0 10px;
    border-radius: var(--radius-pill);
    border: 1px solid var(--line-strong);
    background: transparent;
    color: var(--text);
    font-size: var(--fs-s);
  }
  .chip[aria-pressed="true"] {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .chip .n {
    color: var(--text-2);
  }
  .cdot {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--acc);
    flex: none;
  }
  .unreadonly {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .via {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin: 0 0 var(--sp-3);
    padding: 2px 10px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .via b {
    color: var(--text);
  }
  .bulk {
    display: grid;
    justify-items: center;
    align-content: center;
    gap: var(--sp-3);
    min-height: 60%;
    color: var(--text-2);
    text-align: center;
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
  .bulkactions label {
    font-size: var(--fs-s);
    text-align: left;
  }
</style>
