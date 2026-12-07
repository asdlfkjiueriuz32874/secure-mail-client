<script lang="ts">
  // Einstellungen → Darstellung → Labels: umbenennen und entfernen. Angelegt
  // und gesetzt werden Labels an der Nachricht (Knopf „Labels“).
  import { onMount } from "svelte";
  import * as api from "./api";
  import PalettePicker from "./PalettePicker.svelte";
  import { labelColor } from "./davcolors";

  let labels = $state<api.Label[]>([]);
  let editing = $state<string | null>(null);
  let name = $state("");
  let confirm = $state<string | null>(null);
  let error = $state("");
  let info = $state("");

  async function load() {
    try {
      labels = await api.labelsList();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function run(f: () => Promise<unknown>, done: string) {
    error = "";
    info = "";
    try {
      await f();
      info = done;
      editing = null;
      confirm = null;
      await load();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function setColor(l: api.Label, color: string | null) {
    error = "";
    info = "";
    try {
      const n = await api.labelSetColor(l.keyword, color);
      labels = labels.map((x) => (x.keyword === l.keyword ? n : x));
    } catch (e) {
      error = api.errorText(e);
    }
  }

  onMount(load);
</script>

<h2 id="labels-titel">Labels</h2>
<p class="hint">
  Labels stehen als Schlüsselwörter auf dem Server an der Nachricht und lassen sich mit <code>label:Name</code> suchen.
  Umbenennen ändert nur den Namen. Entfernen nimmt das Label aus dieser Liste; an Nachrichten auf dem Server bleibt
  es stehen und erscheint dann unter seinem ursprünglichen Namen.
</p>
{#if labels.length === 0}
  <p class="hint">Noch keine Labels. Anlegen über den Knopf „Labels“ an einer geöffneten Nachricht.</p>
{/if}
<ul class="labels" aria-labelledby="labels-titel">
  {#each labels as l (l.keyword)}
    <li>
      {#if editing === l.keyword}
        <form onsubmit={(e) => { e.preventDefault(); void run(() => api.labelRename(l.keyword, name), "Umbenannt."); }}>
          <input bind:value={name} maxlength="40" aria-label={`Neuer Name für ${l.name}`} data-testid="label-name" />
          <button type="submit" class="small">Speichern</button>
          <button type="button" class="small secondary" onclick={() => (editing = null)}>Abbrechen</button>
        </form>
      {:else}
        <span class="name">
          <span class="ldot" class:empty={!labelColor(l)} style:--cal-color={labelColor(l)} aria-hidden="true" data-testid="label-farbe"></span>{l.name}
        </span>
        <PalettePicker label={`Farbe für ${l.name}`} group={`label-${l.keyword}`} value={l.color} onchange={(c) => setColor(l, c)} />
        <button type="button" class="small secondary" onclick={() => { editing = l.keyword; name = l.name; confirm = null; }}>Umbenennen</button>
        {#if confirm === l.keyword}
          <button type="button" class="small danger" onclick={() => run(() => api.labelDelete(l.keyword), "Entfernt.")}>Wirklich entfernen</button>
        {:else}
          <button type="button" class="small danger" onclick={() => (confirm = l.keyword)}>Entfernen …</button>
        {/if}
      {/if}
    </li>
  {/each}
</ul>
{#if info}<p class="info" role="status">{info}</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0;
  }
  .labels {
    list-style: none;
    margin: var(--sp-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--sp-1);
  }
  li,
  form {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .name {
    flex: 1;
    min-width: 0;
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
  }
  li {
    flex-wrap: wrap;
  }
  .ldot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  .ldot.empty {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  form input {
    flex: 1;
  }
</style>
