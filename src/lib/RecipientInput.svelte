<script lang="ts">
  // Empfängerfeld mit Vorschlägen aus den Kontakten (ARIA combobox):
  // Vorschläge zum letzten Eintrag nach dem letzten Komma; Pfeiltasten
  // wählen, Eingabe oder Tab übernimmt, Escape schließt. Gesucht wird nur im
  // Tresor (Kern), nichts verlässt das Gerät.
  //
  // Modus `chips` (Verfassen, Variante B): fertige Einträge erscheinen als
  // Chips, das Eingabefeld enthält nur den angefangenen Eintrag. Der
  // gebundene Wert bleibt die vollständige Adresszeile („a, b, angefangen“),
  // damit Schlüsselprüfung, Entwurf und Senden unverändert arbeiten.
  import type { Snippet } from "svelte";
  import * as api from "./api";
  import { applyRecipient, enteredRecipients, lastRecipientToken, recipientChip, recipientParts } from "./format";
  import Icon from "./Icon.svelte";

  let {
    label,
    value = $bindable(""),
    placeholder = "",
    testid,
    chips = false,
    trailing,
    field,
    onchippress,
    onchipmenu,
    dragged = null,
    dropping = null,
  }: {
    label: string;
    value?: string;
    placeholder?: string;
    testid?: string;
    /** Fertige Einträge als Chips anzeigen. */
    chips?: boolean;
    /** Element rechts in der Zeile (z. B. Umschalter Cc/Bcc). */
    trailing?: Snippet;
    /** #191: Kennung als Ziel beim Verschieben von Chips. */
    field?: string;
    /** #191: Druck auf einen Chip (Beginn des Ziehens). */
    onchippress?: (e: PointerEvent, index: number, entry: string) => void;
    /** #191: Menü „Verschieben nach“ eines Chips. */
    onchipmenu?: (index: number, entry: string, from: HTMLElement) => void;
    /** #191: Gerade gezogener Chip dieses Felds. */
    dragged?: number | null;
    /** #191: Ziehen läuft: mögliches Ziel bzw. unter dem Zeiger. */
    dropping?: "possible" | "over" | null;
  } = $props();

  function menuKey(e: KeyboardEvent, i: number, entry: string) {
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      onchipmenu?.(i, entry, e.currentTarget as HTMLElement);
    }
  }

  const parts = $derived(recipientParts(value));
  let inputEl = $state<HTMLInputElement | null>(null);

  /** Fokus ins Eingabefeld (#163: neue Nachricht beginnt im Feld „An“). */
  export function focus() {
    inputEl?.focus();
  }
  let focused = $state(false);
  // Ohne Fokus erscheint auch der letzte Eintrag als Chip (z. B. Entwurf).
  const shown = $derived(!focused && parts.rest.trim() ? [...parts.done, parts.rest.trim()] : parts.done);

  /** Wert aus Chips und angefangenem Eintrag zusammensetzen. */
  function compose(done: string[], rest: string): string {
    return done.length ? `${done.join(", ")}, ${rest}` : rest;
  }

  function chipInput(e: Event & { currentTarget: HTMLInputElement }) {
    focused = true;
    value = compose(parts.done, e.currentTarget.value);
    // Getippte Trenner machen aus dem Text Chips; im Feld bleibt der Rest.
    const rest = recipientParts(value).rest;
    if (e.currentTarget.value !== rest) e.currentTarget.value = rest;
    query();
  }

  function commit() {
    const rest = parts.rest.trim();
    if (!rest) return;
    value = `${compose(parts.done, rest)}, `;
    if (inputEl) inputEl.value = "";
  }

  function removeChip(i: number) {
    const keep = shown.filter((_, j) => j !== i);
    value = focused ? compose(keep, parts.rest) : keep.length ? `${keep.join(", ")}, ` : "";
    inputEl?.focus();
  }

  function chipKey(e: KeyboardEvent) {
    if (open) return key(e);
    if (e.key === "Enter" && parts.rest.trim()) {
      // Eintrag übernehmen statt das Formular abzuschicken.
      e.preventDefault();
      commit();
    } else if (e.key === "Backspace" && (e.currentTarget as HTMLInputElement).value === "" && shown.length > 0) {
      e.preventDefault();
      removeChip(shown.length - 1);
    }
  }

  const uid = `rcpt-${Math.random().toString(36).slice(2, 9)}`;
  let items = $state<api.AddressSuggestion[]>([]);
  let active = $state(-1);
  let open = $state(false);
  let n = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function query() {
    clearTimeout(timer);
    const q = lastRecipientToken(value);
    if (q.length < 1 || q.includes("<")) {
      open = false;
      items = [];
      return;
    }
    const mine = ++n;
    timer = setTimeout(async () => {
      try {
        // Schon eingetragene Adressen nicht noch einmal vorschlagen.
        const have = enteredRecipients(value);
        const r = (await api.suggestAddresses(q)).filter((s) => !have.has(s.email.toLowerCase()));
        if (mine !== n) return;
        items = r;
        active = r.length ? 0 : -1;
        open = r.length > 0;
      } catch {
        open = false;
      }
    }, 150);
  }

  function pick(s: api.AddressSuggestion) {
    value = applyRecipient(value, s);
    if (chips && inputEl) inputEl.value = recipientParts(value).rest;
    open = false;
    items = [];
    active = -1;
  }

  function key(e: KeyboardEvent) {
    if (!open) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      active = (active + 1) % items.length;
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = (active - 1 + items.length) % items.length;
    } else if ((e.key === "Enter" || e.key === "Tab") && active >= 0 && items[active]) {
      e.preventDefault();
      pick(items[active]!);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      open = false;
    }
  }
</script>

{#snippet suggestions()}
  {#if open}
    <ul id={`${uid}-list`} class="list menu" role="listbox" aria-label={`Vorschläge für ${label}`}>
      {#each items as s, i (s.email)}
        <li
          id={`${uid}-opt-${i}`}
          role="option"
          aria-selected={i === active}
          class:active={i === active}
          onmousedown={(e) => {
            e.preventDefault();
            pick(s);
          }}
        >
          <span class="name">{s.name || s.email}</span>
          {#if s.name}<span class="mail">{s.email}</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

{#if chips}
  <div
    class="chiprow"
    class:droppable={dropping !== null}
    class:over={dropping === "over"}
    data-recipient-field={field}
  >
    <label for={uid} class="inline">{label}</label>
    <div class="chips">
      {#if shown.length > 0}
        <ul class="chiplist" aria-label={`Empfänger ${label}`} data-testid={testid ? `${testid}-chips` : undefined}>
          {#each shown as entry, i (`${i}-${entry}`)}
            {@const c = recipientChip(entry)}
            <li
              class="chip"
              class:invalid={!c.valid}
              class:movable={!!onchippress}
              class:dragged={dragged === i}
              title={c.valid ? c.address : `Keine gültige Adresse: ${entry}`}
              onpointerdown={onchippress ? (e) => onchippress(e, i, entry) : undefined}
              oncontextmenu={onchipmenu
                ? (e) => {
                    e.preventDefault();
                    onchipmenu(i, entry, e.currentTarget.querySelector<HTMLElement>(".chiplabel")!);
                  }
                : undefined}
            >
              {#if onchipmenu}
                <button
                  type="button"
                  class="chiplabel"
                  data-chip={i}
                  aria-haspopup="menu"
                  aria-label={`${c.label} in ${label}: verschieben`}
                  onclick={(e) => onchipmenu(i, entry, e.currentTarget)}
                  onkeydown={(e) => menuKey(e, i, entry)}><span>{c.label}</span></button
                >
              {:else}
                <span>{c.label}</span>
              {/if}
              <button type="button" class="chipx" aria-label={`Empfänger ${c.label} entfernen`} onclick={() => removeChip(i)}>
                <Icon name="close" size="s" />
              </button>
            </li>
          {/each}
        </ul>
      {/if}
      <input
        id={uid}
        bind:this={inputEl}
        value={focused ? parts.rest : ""}
        placeholder={shown.length ? "" : placeholder}
        autocomplete="off"
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={open}
        aria-controls={`${uid}-list`}
        aria-activedescendant={open && active >= 0 ? `${uid}-opt-${active}` : undefined}
        oninput={chipInput}
        onkeydown={chipKey}
        onfocus={() => (focused = true)}
        onblur={() =>
          setTimeout(() => {
            open = false;
            commit();
            focused = document.activeElement === inputEl;
          }, 120)}
        data-testid={testid}
      />
    </div>
    {#if trailing}{@render trailing()}{/if}
    {@render suggestions()}
  </div>
{:else}
  <div class="field">
    <label for={uid}>{label}</label>
    <input
      id={uid}
      bind:value
      {placeholder}
      autocomplete="off"
      role="combobox"
      aria-autocomplete="list"
      aria-expanded={open}
      aria-controls={`${uid}-list`}
      aria-activedescendant={open && active >= 0 ? `${uid}-opt-${active}` : undefined}
      oninput={query}
      onkeydown={key}
      onblur={() => setTimeout(() => (open = false), 120)}
      data-testid={testid}
    />
    {@render suggestions()}
  </div>
{/if}

<style>
  .field {
    position: relative;
    display: grid;
    gap: var(--sp-1);
  }
  label {
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  /* Aussehen aus .menu (app.css); hier nur Lage und Größe. */
  .list {
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    z-index: 15;
    max-height: 240px;
    overflow: auto;
  }
  li {
    display: flex;
    gap: var(--sp-2);
    align-items: baseline;
    padding: 4px 10px;
    border-radius: 5px;
    cursor: default;
  }
  li:hover:not(.active) {
    background: var(--bg-hover);
  }
  li.active {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  li.active .mail {
    color: var(--on-accent);
  }
  .mail {
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  /* Variante B: eine Zeile mit Beschriftung, Chips und Eingabe. */
  .chiprow {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 36px;
    padding: var(--sp-1) 0;
    border-bottom: 1px solid var(--line);
  }
  .chiprow:focus-within {
    border-bottom-color: var(--focus);
    box-shadow: 0 1px 0 var(--focus);
  }
  label.inline {
    flex: none;
    min-width: 52px;
  }
  .chips {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
  }
  .chiplist {
    display: contents;
    list-style: none;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    max-width: 100%;
    padding: 1px 2px 1px var(--sp-2);
    border-radius: var(--radius-pill);
    background: var(--accent-soft);
    color: var(--text);
    font-size: var(--fs-s);
    cursor: default;
  }
  .chip span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chiplabel {
    all: unset;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    border-radius: var(--radius-s);
  }
  .chiplabel:focus-visible {
    outline: 2px solid var(--focus);
  }
  .chip.movable {
    cursor: grab;
    user-select: none;
    -webkit-user-select: none;
    touch-action: none;
  }
  .chip.movable .chiplabel {
    cursor: grab;
  }
  .chip.dragged {
    opacity: 0.5;
  }
  .chiprow.droppable {
    outline: 1px dashed var(--line-strong);
    outline-offset: -1px;
    border-radius: var(--radius-s);
  }
  .chiprow.over {
    outline: 2px solid var(--focus);
    background: var(--bg-hover);
  }
  .chip.invalid {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--danger);
  }
  .chipx {
    all: unset;
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-pill);
    color: var(--text-2);
    cursor: pointer;
  }
  .chipx:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  .chipx:focus-visible {
    outline: 2px solid var(--focus);
  }
  .chips input {
    flex: 1;
    min-width: 140px;
    border: 0;
    background: transparent;
    box-shadow: none;
    padding: 2px 0;
    outline: none;
  }
</style>
