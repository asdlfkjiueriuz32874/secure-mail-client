<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import { listDate, listSubject } from "./format";

  let { accountId, onOpen }: { accountId: string; onOpen: (d: api.StoredDraft) => void } = $props();

  let items = $state<api.DraftSummary[]>([]);
  let error = $state("");
  let confirmId = $state<number | null>(null);

  async function load() {
    try {
      items = await api.listDrafts(accountId);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function open(id: number) {
    try {
      onOpen(await api.openDraft(accountId, id));
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function remove(id: number) {
    if (confirmId !== id) {
      confirmId = id;
      return;
    }
    confirmId = null;
    try {
      await api.deleteDraft(accountId, id);
      await load();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  onMount(load);
</script>

<section class="drafts">
  <h2>Entwürfe</h2>
  <p class="hint">Entwürfe liegen nur verschlüsselt im Tresor auf diesem Gerät, nicht auf dem Server.</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if items.length === 0}
    <p class="hint">Keine Entwürfe.</p>
  {/if}
  <ul>
    {#each items as d (d.id)}
      <li>
        <button type="button" class="open" onclick={() => open(d.id)}>
          <span class="subj">{d.subject.trim() ? listSubject(d.subject) : "(kein Betreff)"}</span>
          <span class="meta">{d.to.trim() || "(kein Empfänger)"} · {listDate(d.updated)}</span>
          {#if d.protected}<span class="meta">Antwort auf verschlüsselte Nachricht</span>{/if}
        </button>
        <button type="button" class="small secondary" onclick={() => remove(d.id)}>
          {confirmId === d.id ? "Wirklich löschen" : "Löschen"}
        </button>
      </li>
    {/each}
  </ul>
</section>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    border-bottom: 1px solid #eceff2;
    padding: 0.4rem 0;
  }
  button.open {
    all: unset;
    flex: 1;
    display: grid;
    cursor: pointer;
    min-width: 0;
  }
  button.open:focus-visible {
    outline: 2px solid #1f5fbf;
  }
  .subj,
  .meta {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    font-size: 0.85rem;
    color: #4a5560;
  }
  button.small {
    padding: 0.2rem 0.5rem;
    font-size: 0.8rem;
  }
</style>
