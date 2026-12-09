<script lang="ts">
  // Aliase eines Kontos (#152, Feature 42): weitere Absenderadressen, im
  // Tresor. Bei vom Relay eingerichteten Konten nur lesbar.
  import * as api from "./api";

  let { accountId, accountName, readonly }: { accountId: string; accountName: string; readonly: boolean } = $props();

  const MAX = 20;
  let list = $state<api.Alias[]>([]);
  let form = $state<{ id: number | null; email: string; name: string } | null>(null);
  let error = $state("");
  // Laden fehlgeschlagen: Hinweis statt Alarm (keine Nutzeraktion).
  let loadFailed = $state(false);
  let busy = $state(false);

  $effect(() => {
    const id = accountId;
    let gone = false;
    api.aliasesList(id).then(
      (l) => {
        if (gone) return;
        list = l ?? [];
        loadFailed = false;
      },
      () => {
        if (!gone) loadFailed = true;
      },
    );
    return () => {
      gone = true;
    };
  });

  async function save() {
    if (!form) return;
    busy = true;
    error = "";
    try {
      const name = form.name.trim();
      const a = await api.aliasSave(accountId, form.id, form.email, name === "" ? null : name);
      list = [...list.filter((x) => x.id !== a.id), a].sort((x, y) => x.email.localeCompare(y.email));
      form = null;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function remove(a: api.Alias) {
    busy = true;
    error = "";
    try {
      await api.aliasDelete(accountId, a.id);
      list = list.filter((x) => x.id !== a.id);
      if (form?.id === a.id) form = null;
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="aliases" data-testid="aliase">
  {#if loadFailed}
    <p class="hint">Aliase konnten nicht geladen werden.</p>
  {:else if list.length === 0}
    <p class="hint">Keine Aliase. Aliase sind weitere Absenderadressen dieses Kontos, z. B. info@ oder support@.</p>
  {:else}
    <ul aria-label={`Aliase von ${accountName}`}>
      {#each list as a (a.id)}
        <li data-testid="alias">
          <span class="addr">
            {#if a.name}<b>{a.name}</b>{" "}&lt;{a.email}&gt;{:else}{a.email}{/if}
            {#if a.managed}<span class="badge">vom Relay</span>{/if}
          </span>
          {#if !readonly && !a.managed}
            <span class="btns">
              <button
                type="button"
                class="small secondary"
                onclick={() => (form = { id: a.id, email: a.email, name: a.name ?? "" })}
                disabled={busy}
                aria-label={`Alias ${a.email} bearbeiten`}>Bearbeiten</button
              >
              <button
                type="button"
                class="small danger"
                onclick={() => remove(a)}
                disabled={busy}
                aria-label={`Alias ${a.email} löschen`}>Löschen</button
              >
            </span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if readonly}
    <p class="hint" data-testid="aliase-relay">Vom Relay eingerichtet: Die Aliase werden dort verwaltet.</p>
  {:else if form}
    <form
      class="aliasform"
      aria-label={form.id === null ? "Alias hinzufügen" : "Alias bearbeiten"}
      onsubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <label for={`alias-mail-${accountId}`}>E-Mail-Adresse</label>
      <input
        id={`alias-mail-${accountId}`}
        type="email"
        bind:value={form.email}
        maxlength="254"
        required
        autocomplete="off"
        data-testid="alias-adresse"
      />
      <label for={`alias-name-${accountId}`}>Anzeigename (optional)</label>
      <input id={`alias-name-${accountId}`} bind:value={form.name} maxlength="100" autocomplete="off" data-testid="alias-name" />
      <div class="row">
        <button type="submit" class="small" disabled={busy || form.email.trim() === ""} data-testid="alias-speichern">Speichern</button>
        <button type="button" class="small secondary" onclick={() => (form = null)} disabled={busy}>Abbrechen</button>
      </div>
    </form>
  {:else}
    <div class="row">
      <button
        type="button"
        class="small secondary"
        onclick={() => (form = { id: null, email: "", name: "" })}
        disabled={busy || list.length >= MAX}
        data-testid="alias-neu">Alias hinzufügen</button
      >
      {#if list.length >= MAX}<small class="hint">Höchstens {MAX} Aliase je Konto.</small>{/if}
    </div>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .aliases {
    display: grid;
    gap: var(--sp-2);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-2);
    min-height: 32px;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .addr {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .btns {
    display: flex;
    gap: var(--sp-1);
    flex: none;
  }
  .badge {
    margin-left: var(--sp-1);
    padding: 0 var(--sp-1);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
    color: var(--text-2);
    border: 1px solid var(--line);
  }
  .aliasform {
    display: grid;
    gap: var(--sp-1);
  }
  .aliasform input {
    width: 100%;
    max-width: var(--field-w);
    box-sizing: border-box;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .hint {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--fs-s);
  }
</style>
