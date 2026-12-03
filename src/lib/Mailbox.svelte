<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import { folderLabel, listDate, listSubject, senderName } from "./format";
  import MessageView from "./MessageView.svelte";
  import Compose from "./Compose.svelte";
  import Outbox from "./Outbox.svelte";
  import Drafts from "./Drafts.svelte";
  import { emptyDraft, fromStoredDraft, replyDraft, type ComposeDraft } from "./format";

  type Draft = ComposeDraft;
  // Rechter Bereich: Lesen, Schreiben, Entwürfe oder Postausgang.
  let pane = $state<
    | { kind: "read" }
    | { kind: "compose"; accountId: string; draft: Draft }
    | { kind: "outbox"; accountId: string }
    | { kind: "drafts"; accountId: string }
  >({ kind: "read" });

  function compose(accountId: string) {
    pane = { kind: "compose", accountId, draft: emptyDraft() };
  }

  async function reply(all: boolean) {
    if (!selected || openId === null) return;
    const accountId = selected.accountId;
    const own = accounts.find((a) => a.id === accountId)?.email ?? "";
    const messageId = openId;
    await guard(async () => {
      const info = await api.replyInfo(accountId, messageId);
      const intro = `${info.from || "Absender"} schrieb:`;
      pane = { kind: "compose", accountId, draft: replyDraft(info, messageId, own, all, intro) };
    });
  }

  let accounts = $state<api.Account[]>([]);
  let folders = $state<Record<string, api.Folder[]>>({});
  let selected = $state<{ accountId: string; folderId: number } | null>(null);
  let messages = $state<api.MessageRow[]>([]);
  let openId = $state<number | null>(null);
  let reading = $state<api.ReadResult | null>(null);
  let syncing = $state<Set<string>>(new Set());
  let error = $state("");

  async function loadAccounts() {
    accounts = await api.listAccounts();
    for (const a of accounts) await loadFolders(a.id);
    const first = accounts[0];
    if (!selected && first) {
      const inbox = folders[first.id]?.find((f) => f.specialUse === "inbox");
      if (inbox) await selectFolder(first.id, inbox.id);
    }
  }

  async function loadFolders(accountId: string) {
    folders[accountId] = await api.listFolders(accountId);
  }

  async function selectFolder(accountId: string, folderId: number) {
    pane = { kind: "read" };
    selected = { accountId, folderId };
    openId = null;
    reading = null;
    await loadMessages();
  }

  async function loadMessages() {
    if (!selected) return;
    messages = await api.listMessages(selected.accountId, selected.folderId);
  }

  // Löschen: in den Papierkorb ohne Rückfrage (wiederherstellbar); im
  // Papierkorb oder ohne Papierkorb endgültig, nur nach Bestätigung.
  let confirmDelete = $state(false);
  let deleting = $state(false);
  const permanentHere = $derived.by(() => {
    if (!selected) return false;
    const fs = folders[selected.accountId] ?? [];
    const current = fs.find((f) => f.id === selected!.folderId);
    return current?.specialUse === "trash" || !fs.some((f) => f.specialUse === "trash" && f.selectable);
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
    try {
      reading = await api.readMessage(selected.accountId, m.id);
    } catch (e) {
      error = api.errorText(e);
    }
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

<div class="mailbox">
  <nav class="folders" aria-label="Ordner">
    {#if accounts.length === 0}
      <p class="hint">Noch kein Konto. Lege unter „Einstellungen“ ein Konto an.</p>
    {/if}
    {#each accounts as a (a.id)}
      <div class="account">
        <div class="account-head">
          <strong title={a.email}>{a.name}</strong>
          <button
            type="button"
            class="small secondary"
            onclick={() => sync(a.id)}
            disabled={syncing.has(a.id)}
            title="Jetzt abgleichen"
          >
            {syncing.has(a.id) ? "Abgleich …" : "Abgleichen"}
          </button>
        </div>
        <div class="account-tools">
          <button type="button" class="small" onclick={() => compose(a.id)}>Neue Nachricht</button>
          <button
            type="button"
            class="folder"
            class:active={pane.kind === "drafts" && pane.accountId === a.id}
            onclick={() => (pane = { kind: "drafts", accountId: a.id })}>Entwürfe (lokal)</button
          >
          <button
            type="button"
            class="folder"
            class:active={pane.kind === "outbox" && pane.accountId === a.id}
            onclick={() => (pane = { kind: "outbox", accountId: a.id })}>Postausgang</button
          >
        </div>
        <ul>
          {#each folders[a.id] ?? [] as f (f.id)}
            <li>
              <button
                type="button"
                class="folder"
                class:active={selected?.folderId === f.id}
                disabled={!f.selectable}
                onclick={() => guard(() => selectFolder(a.id, f.id))}
              >
                <span>{folderLabel(f)}</span>
                {#if f.unread > 0}<span class="badge">{f.unread}</span>{/if}
              </button>
            </li>
          {/each}
        </ul>
      </div>
    {/each}
  </nav>

  <div class="list" role="region" aria-label="Nachrichten">
    {#if selected && messages.length === 0}
      <p class="hint pad">Keine Nachrichten in diesem Ordner.</p>
    {/if}
    <ul>
      {#each messages as m (m.id)}
        <li>
          <button type="button" class="row" class:unread={!m.seen} class:active={openId === m.id} onclick={() => open(m)}>
            <span class="from">{senderName(m.from)}</span>
            <span class="date">{listDate(m.date)}</span>
            <span class="subj">
              {#if m.flagged}<span class="flag" title="Markiert">★</span>{/if}
              {#if m.hasAttachments}<span title="Anhang">📎</span>{/if}
              {listSubject(m.subject)}
            </span>
          </button>
        </li>
      {/each}
    </ul>
  </div>

  <div class="reader" role="region" aria-label="Nachricht">
    {#if error}<p class="error" role="alert">{error}</p>{/if}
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
          onOpen={(d) => (pane = { kind: "compose", accountId: (pane as { accountId: string }).accountId, draft: fromStoredDraft(d) })}
        />
      {/key}
    {:else if pane.kind === "outbox"}
      {#key pane.accountId}
        <Outbox accountId={pane.accountId} />
      {/key}
    {:else if reading}
      <div class="msg-tools">
        <button type="button" class="small secondary" onclick={removeOpen} disabled={deleting} data-testid="loeschen">
          {#if deleting}
            Wird gelöscht …
          {:else if permanentHere}
            {confirmDelete ? "Endgültig löschen bestätigen" : "Endgültig löschen …"}
          {:else}
            In den Papierkorb
          {/if}
        </button>
        {#if confirmDelete}
          <button type="button" class="small secondary" onclick={() => (confirmDelete = false)}>Abbrechen</button>
          <span class="hint" data-testid="loeschen-hinweis">Die Nachricht wird auf dem Server unwiderruflich entfernt.</span>
        {/if}
      </div>
      <MessageView
        result={reading}
        onReply={reading.state === "ok" ? () => reply(false) : undefined}
        onReplyAll={reading.state === "ok" ? () => reply(true) : undefined}
        onExport={selected && openId !== null
          ? (index) => api.exportAttachment(selected!.accountId, openId!, index)
          : undefined}
      />
    {:else if openId !== null}
      <p class="hint">Wird geladen …</p>
    {:else}
      <p class="hint">Keine Nachricht ausgewählt.</p>
    {/if}
  </div>
</div>

<style>
  .mailbox {
    display: grid;
    grid-template-columns: 220px minmax(260px, 360px) 1fr;
    height: 100%;
    min-height: 0;
  }
  .folders,
  .list,
  .reader {
    overflow-y: auto;
    min-height: 0;
  }
  .folders {
    border-right: 1px solid #dde1e6;
    padding: 0.75rem 0.5rem;
  }
  .account-tools {
    display: grid;
    gap: 0.2rem;
    margin: 0.25rem 0 0.4rem;
  }
  .account-tools > button.small {
    justify-self: start;
    margin-left: 0.25rem;
  }
  .account + .account {
    margin-top: 1rem;
  }
  .account-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    padding: 0 0.25rem 0.25rem;
  }
  .account-head strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  button.folder,
  button.row {
    all: unset;
    box-sizing: border-box;
    width: 100%;
    cursor: pointer;
  }
  button.folder {
    display: flex;
    justify-content: space-between;
    padding: 0.3rem 0.5rem;
    border-radius: 5px;
  }
  button.folder:disabled {
    color: #9aa1a9;
    cursor: default;
  }
  button.folder.active,
  button.row.active {
    background: #dbe7f7;
  }
  button.folder:focus-visible,
  button.row:focus-visible {
    outline: 2px solid #1f5fbf;
  }
  .badge {
    font-size: 0.8rem;
    font-weight: 600;
    color: #1f5fbf;
  }
  .list {
    border-right: 1px solid #dde1e6;
  }
  button.row {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 0.1rem 0.5rem;
    padding: 0.55rem 0.75rem;
    border-bottom: 1px solid #eceff2;
  }
  .row .from,
  .row .subj {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row .subj {
    grid-column: 1 / -1;
    color: #4a525a;
    font-size: 0.9rem;
  }
  .row .date {
    font-size: 0.8rem;
    color: #6b737c;
  }
  .row.unread .from,
  .row.unread .subj {
    font-weight: 650;
    color: inherit;
  }
  .flag {
    color: #c78a00;
  }
  .reader {
    padding: 1rem 1.25rem;
  }
  .msg-tools {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    margin-bottom: 0.5rem;
  }
  .pad {
    padding: 0.75rem;
  }
  button.small {
    padding: 0.2rem 0.5rem;
    font-size: 0.8rem;
  }
</style>
