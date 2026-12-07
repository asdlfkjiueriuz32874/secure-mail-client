<script lang="ts">
  // Seitenleiste für Kalender und Kontakte: Sammlungen je DAV-Konto mit
  // Auswahlkästchen (ein- und ausblenden), Abgleich, Neu-Knopf.
  import type * as api from "./api";
  import RelayStatus from "./RelayStatus.svelte";
  import Icon from "./Icon.svelte";
  import ModeSwitch, { type Mode } from "./ModeSwitch.svelte";
  import { collectionColor } from "./davcolors";

  let {
    mode,
    kind,
    accounts,
    collections,
    syncing,
    onmode,
    ontoggle,
    onsync,
    onnew,
    onsettings,
    onlock,
  }: {
    mode: Mode;
    kind: "calendar" | "addressbook";
    accounts: api.DavAccount[];
    collections: api.DavCollection[];
    syncing: Set<string>;
    onmode: (m: Mode) => void;
    ontoggle: (c: api.DavCollection) => void;
    onsync: () => void;
    onnew: () => void;
    onsettings: () => void;
    onlock: () => void;
  } = $props();

  const mine = $derived(collections.filter((c) => c.kind === kind));
  // Sammlungen nur auf diesem Gerät (ohne DAV-Konto in `accounts`).
  const local = $derived(mine.filter((c) => c.local));
  const newLabel = $derived(kind === "calendar" ? "Neuer Termin" : "Neuer Kontakt");
</script>

<aside class="sidebar" aria-label={kind === "calendar" ? "Kalender" : "Adressbücher"}>
  <div class="titlebar" data-tauri-drag-region>
    {#if mine.length > 0}
      <button type="button" class="iconbtn" title="Abgleichen" aria-label="Abgleichen" onclick={onsync}>
        <Icon name="sync" />
      </button>
      <button type="button" class="iconbtn" title={newLabel} aria-label={newLabel} onclick={onnew} data-testid="neu">
        <Icon name="plus" />
      </button>
    {/if}
  </div>

  <ModeSwitch {mode} {onmode} />

  <nav class="scroll" aria-label={kind === "calendar" ? "Kalender" : "Adressbücher"}>
    {#if accounts.length === 0 && mine.length === 0}
      <p class="hint pad">
        Noch kein Kalender- oder Kontaktkonto. Lege unter „Einstellungen → Kalender &amp; Kontakte“ ein Konto an
        oder schalte dort „Kalender und Adressbuch nur auf diesem Gerät“ ein.
      </p>
    {:else if mine.length === 0}
      <p class="hint pad">{kind === "calendar" ? "Keine Kalender gefunden." : "Keine Adressbücher gefunden."}</p>
    {/if}
    {#if local.length > 0}
      <div class="account" data-testid="lokal-gruppe">
        <div class="acc-head"><span class="acc-name">Auf diesem Gerät</span></div>
        <ul>
          {#each local as c (c.id)}
            <li>
              <label class="item">
                <input type="checkbox" checked={c.enabled} onchange={() => ontoggle(c)} />
                <span class="swatch" style:--cal-color={collectionColor(c)} aria-hidden="true"></span>
                <span class="lbl">{c.name}</span>
                <span class="count" aria-label={`${c.count} Einträge`}>{c.count}</span>
              </label>
            </li>
          {/each}
        </ul>
      </div>
    {/if}
    {#each accounts as a (a.id)}
      {@const list = mine.filter((c) => c.accountId === a.id && !c.local)}
      {#if list.length > 0}
        <div class="account">
          <div class="acc-head">
            <span class="acc-name" title={a.url}>{a.name}</span>
            {#if syncing.has(a.id)}<span class="busy" role="status">Abgleich …</span>{/if}
          </div>
          <ul>
            {#each list as c (c.id)}
              <li>
                <label class="item">
                  <input type="checkbox" checked={c.enabled} onchange={() => ontoggle(c)} />
                  <span class="swatch" style:--cal-color={collectionColor(c)} aria-hidden="true"></span>
                  <span class="lbl">{c.name}</span>
                  <span class="count" aria-label={`${c.count} Einträge`}>{c.count}</span>
                </label>
              </li>
            {/each}
          </ul>
        </div>
      {/if}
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
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .acc-name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .busy {
    font-weight: 400;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    height: var(--row-sidebar);
    padding: 0 var(--sp-2);
    border-radius: var(--radius-s);
    margin: 0;
    font-weight: 400;
    color: var(--text);
    cursor: pointer;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item input {
    margin: 0;
    accent-color: var(--accent);
  }
  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--cal-color);
    flex: none;
  }
  .lbl {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    font-size: var(--fs-xs);
    color: var(--text-2);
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
</style>
