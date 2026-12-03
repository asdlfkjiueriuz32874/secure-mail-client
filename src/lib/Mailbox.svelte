<script lang="ts">
  // Drei Spalten: Seitenleiste | Nachrichtenliste | Lesebereich.
  // - Die Liste lässt sich am Zieh-Griff zwischen Min- und Max-Breite ändern.
  // - Der Lesebereich lässt sich ein- und ausklappen (Knopf oder Strg/⌘+⇧+M);
  //   die Auswahl bleibt dabei erhalten.
  // - Breite und Klapp-Zustand speichert der Kern in der App-Konfiguration,
  //   die zuletzt gewählte Nachricht im Tresor.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { folderLabel } from "./format";
  import { prefs, LIST_DEFAULT, LIST_MAX, LIST_MIN } from "./prefs.svelte";
  import MessageView from "./MessageView.svelte";
  import MessageList from "./MessageList.svelte";
  import Sidebar from "./Sidebar.svelte";
  import Splitter from "./Splitter.svelte";
  import Compose from "./Compose.svelte";
  import Outbox from "./Outbox.svelte";
  import Drafts from "./Drafts.svelte";
  import Icon from "./Icon.svelte";
  import { emptyDraft, fromStoredDraft, replyDraft, type ComposeDraft } from "./format";

  let { onsettings = () => {}, onlock = () => {} }: { onsettings?: () => void; onlock?: () => void } = $props();

  type Place =
    | { kind: "folder"; accountId: string; folderId: number }
    | { kind: "drafts"; accountId: string }
    | { kind: "outbox"; accountId: string };

  // Rechter Bereich: Lesen, Schreiben, Entwürfe oder Postausgang.
  let pane = $state<
    | { kind: "read" }
    | { kind: "compose"; accountId: string; draft: ComposeDraft }
    | { kind: "outbox"; accountId: string }
    | { kind: "drafts"; accountId: string }
  >({ kind: "read" });

  let accounts = $state<api.Account[]>([]);
  let folders = $state<Record<string, api.Folder[]>>({});
  let selected = $state<{ accountId: string; folderId: number } | null>(null);
  let messages = $state<api.MessageRow[]>([]);
  let openId = $state<number | null>(null);
  let reading = $state<api.ReadResult | null>(null);
  let syncing = $state<Set<string>>(new Set());
  let error = $state("");
  let filter = $state("");

  const current = $derived<Place | null>(
    pane.kind === "drafts" || pane.kind === "outbox"
      ? { kind: pane.kind, accountId: pane.accountId }
      : selected
        ? { kind: "folder", ...selected }
        : null,
  );

  const folder = $derived(selected ? folders[selected.accountId]?.find((f) => f.id === selected!.folderId) : undefined);
  const account = $derived(selected ? accounts.find((a) => a.id === selected!.accountId) : undefined);
  const listTitle = $derived(folder ? folderLabel(folder) : "Nachrichten");
  const listSubtitle = $derived(
    account ? `${account.name}${folder && folder.unread > 0 ? ` · ${folder.unread} ungelesen` : ""}` : "",
  );

  // Schreiben, Entwürfe und Postausgang brauchen den Lesebereich.
  function showPane(p: typeof pane) {
    pane = p;
    if (p.kind !== "read" && prefs.readerCollapsed) prefs.setReaderCollapsed(false);
  }

  function compose(accountId: string) {
    showPane({ kind: "compose", accountId, draft: emptyDraft() });
  }

  async function reply(all: boolean) {
    if (!selected || openId === null) return;
    const accountId = selected.accountId;
    const own = accounts.find((a) => a.id === accountId)?.email ?? "";
    const messageId = openId;
    await guard(async () => {
      const info = await api.replyInfo(accountId, messageId);
      const intro = `${info.from || "Absender"} schrieb:`;
      showPane({ kind: "compose", accountId, draft: replyDraft(info, messageId, own, all, intro) });
    });
  }

  async function loadAccounts() {
    accounts = await api.listAccounts();
    for (const a of accounts) await loadFolders(a.id);
    if (selected) return;
    // Zuletzt gewählte Nachricht aus dem Tresor wiederherstellen.
    const saved = await api.uiSelectionGet().catch(() => null);
    if (selected) return; // Nutzer hat inzwischen selbst gewählt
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
    if (!selected) return;
    void api.uiSelectionSet({ ...selected, messageId: openId }).catch(() => {});
  }

  async function selectFolder(accountId: string, folderId: number, save = true) {
    pane = { kind: "read" };
    selected = { accountId, folderId };
    openId = null;
    reading = null;
    filter = "";
    await loadMessages();
    if (save) remember();
  }

  async function loadMessages() {
    if (!selected) return;
    messages = await api.listMessages(selected.accountId, selected.folderId);
  }

  function selectPlace(p: Place) {
    if (p.kind === "folder") void guard(() => selectFolder(p.accountId, p.folderId));
    else showPane({ kind: p.kind, accountId: p.accountId });
  }

  // Löschen: in den Papierkorb ohne Rückfrage (wiederherstellbar); im
  // Papierkorb oder ohne Papierkorb endgültig, nur nach Bestätigung.
  let confirmDelete = $state(false);
  let deleting = $state(false);
  const permanentHere = $derived.by(() => {
    if (!selected) return false;
    const fs = folders[selected.accountId] ?? [];
    const cur = fs.find((f) => f.id === selected!.folderId);
    return cur?.specialUse === "trash" || !fs.some((f) => f.specialUse === "trash" && f.selectable);
  });

  async function removeOpen() {
    if (!selected || openId === null) return;
    if (permanentHere && !confirmDelete) {
      confirmDelete = true;
      return;
    }
    const { accountId, folderId } = selected;
    const id = openId;
    deleting = true;
    error = "";
    try {
      await api.deleteMessages(accountId, folderId, [id], permanentHere);
      messages = messages.filter((m) => m.id !== id);
      openId = null;
      reading = null;
      remember();
      await loadFolders(accountId);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      deleting = false;
      confirmDelete = false;
    }
  }

  async function open(m: api.MessageRow) {
    if (!selected) return;
    pane = { kind: "read" };
    confirmDelete = false;
    openId = m.id;
    reading = null;
    remember();
    if (prefs.readerCollapsed) return; // Auswahl merken, Inhalt erst beim Aufklappen laden
    await loadOpen();
  }

  async function loadOpen() {
    if (!selected || openId === null) return;
    const id = openId;
    try {
      const r = await api.readMessage(selected.accountId, id);
      if (openId === id) reading = r;
    } catch (e) {
      error = api.errorText(e);
    }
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
    void guard(loadAccounts);
    const unlisten = api.onSync((e) => {
      const next = new Set(syncing);
      if (e.state === "running") next.add(e.accountId);
      else next.delete(e.accountId);
      syncing = next;
      if (e.state === "error" && e.message) {
        const name = accounts.find((a) => a.id === e.accountId)?.name ?? "Konto";
        error = `${name}: ${e.message}`;
      }
      if (e.state === "done") {
        void guard(async () => {
          await loadFolders(e.accountId);
          if (!selected) await loadAccounts();
          else if (selected.accountId === e.accountId) await loadMessages();
        });
      }
    });
    return () => void unlisten.then((f) => f());
  });
</script>

<svelte:window onkeydown={shortcut} />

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
  />

  <MessageList
    title={listTitle}
    subtitle={listSubtitle}
    {messages}
    selectedId={openId}
    readerCollapsed={prefs.readerCollapsed}
    onopen={(m) => void open(m)}
    ontogglereader={toggleReader}
    bind:filter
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
        <button type="button" class="iconbtn" aria-label="Weiterleiten (folgt)" title="Weiterleiten – folgt in einer späteren Etappe" aria-disabled="true">
          <Icon name="forward" />
        </button>
        <span class="sep" role="separator"></span>
        <button type="button" class="iconbtn" aria-label="Archivieren (folgt)" title="Archivieren – folgt in einer späteren Etappe" aria-disabled="true">
          <Icon name="archive" />
        </button>
        <button
          type="button"
          class="iconbtn"
          class:danger={confirmDelete}
          onclick={removeOpen}
          disabled={deleting || openId === null || !reading || pane.kind !== "read"}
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
        <button type="button" class="iconbtn" aria-label="Markieren (folgt)" title="Markieren – folgt in einer späteren Etappe" aria-disabled="true">
          <Icon name="flag" />
        </button>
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

      <div class="content">
        {#if error}<p class="error" role="alert">{error}</p>{/if}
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
              onDone={() => (pane = { kind: "outbox", accountId: (pane as { accountId: string }).accountId })}
              onCancel={() => (pane = { kind: "read" })}
            />
          {/key}
        {:else if pane.kind === "drafts"}
          {#key pane.accountId}
            <Drafts
              accountId={pane.accountId}
              onOpen={(d) => showPane({ kind: "compose", accountId: (pane as { accountId: string }).accountId, draft: fromStoredDraft(d) })}
            />
          {/key}
        {:else if pane.kind === "outbox"}
          {#key pane.accountId}
            <Outbox accountId={pane.accountId} />
          {/key}
        {:else if reading}
          <MessageView
            result={reading}
            onExport={selected && openId !== null
              ? (index) => api.exportAttachment(selected!.accountId, openId!, index)
              : undefined}
          />
        {:else if openId !== null}
          <p class="hint">Wird geladen …</p>
        {:else}
          <p class="hint empty">Keine Nachricht ausgewählt.</p>
        {/if}
      </div>
    </section>
  {/if}
</div>

<style>
  .mailbox {
    display: grid;
    grid-template-columns: var(--col-sidebar) var(--col-list) auto minmax(0, 1fr);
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
    overflow-y: auto;
    padding: var(--sp-5) var(--sp-6);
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
</style>
