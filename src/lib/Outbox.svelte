<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import { fullDate, outboxLabel } from "./format";

  let { accountId, onpassword = () => {} }: { accountId: string; onpassword?: () => void } = $props();
  let items = $state<api.OutboxItem[]>([]);
  let error = $state("");
  let confirmResend = $state<number | null>(null);

  async function load() {
    try {
      items = await api.listOutbox(accountId);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function act(f: () => Promise<void>) {
    error = "";
    try {
      await f();
    } catch (e) {
      error = api.errorText(e);
    }
    confirmResend = null;
    await load();
  }

  onMount(() => {
    void load();
    const un = api.onOutbox((id) => {
      if (id === accountId) void load();
    });
    return () => void un.then((f) => f());
  });
</script>

{#if items.length === 0}
  <p class="hint">Keine Nachrichten, die auf den Versand warten.</p>
{/if}
<ul class="outbox">
  {#each items as i (i.id)}
    <li class:warn={i.status === "unclear" || i.status === "rejected"}>
      <div class="head">
        <strong>{i.subject || "(kein Betreff)"}</strong>
        <span class="hint">{fullDate(i.created)} · {i.recipients} Empfänger</span>
      </div>
      <div class="state" data-testid="state">{outboxLabel(i.status, i.sentCopy)}</div>
      {#if i.error}<div class="hint">{i.error}</div>{/if}
      {#if i.error && api.needsPassword(i.error)}
        <div class="actions">
          <button type="button" class="secondary" onclick={onpassword} data-testid="passwort-eingeben">Passwort eingeben …</button>
        </div>
      {/if}
      {#if i.status === "unclear" || i.status === "rejected"}
        <div class="actions">
          {#if confirmResend === i.id}
            <span class="hint">
              {i.status === "unclear"
                ? "Die Nachricht kann bereits angekommen sein. Erneutes Senden kann zu einer doppelten Zustellung führen."
                : "Erneut senden?"}
            </span>
            <button type="button" onclick={() => act(() => api.resendOutbox(accountId, i.id))}>Trotzdem erneut senden</button>
            <button type="button" class="secondary" onclick={() => (confirmResend = null)}>Abbrechen</button>
          {:else}
            <button type="button" class="secondary" onclick={() => (confirmResend = i.id)}>Erneut senden …</button>
            <button type="button" class="danger" onclick={() => act(() => api.discardOutbox(accountId, i.id))}>Verwerfen</button>
          {/if}
        </div>
      {/if}
    </li>
  {/each}
</ul>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  .outbox {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    gap: var(--sp-2);
  }
  .outbox li {
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    padding: var(--sp-2) var(--sp-3);
    display: grid;
    gap: var(--sp-1);
  }
  .outbox li.warn {
    border-color: var(--danger);
    background: var(--danger-bg);
  }
  .head {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .state {
    font-weight: 600;
  }
</style>
