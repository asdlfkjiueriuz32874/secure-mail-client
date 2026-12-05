<script lang="ts">
  // Empfängerfeld mit Vorschlägen aus den Kontakten (ARIA combobox):
  // Vorschläge zum letzten Eintrag nach dem letzten Komma; Pfeiltasten
  // wählen, Eingabe oder Tab übernimmt, Escape schließt. Gesucht wird nur im
  // Tresor (Kern), nichts verlässt das Gerät.
  import * as api from "./api";
  import { applyRecipient, enteredRecipients, lastRecipientToken } from "./format";

  let {
    label,
    value = $bindable(""),
    placeholder = "",
    testid,
  }: { label: string; value?: string; placeholder?: string; testid?: string } = $props();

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
  {#if open}
    <ul id={`${uid}-list`} class="list" role="listbox" aria-label={`Vorschläge für ${label}`}>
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
</div>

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
  .list {
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    z-index: 15;
    margin: 2px 0 0;
    padding: var(--sp-1);
    list-style: none;
    background: var(--bg-content);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-m);
    box-shadow: var(--shadow-dialog);
    max-height: 240px;
    overflow: auto;
  }
  li {
    display: flex;
    gap: var(--sp-2);
    align-items: baseline;
    padding: var(--sp-1) var(--sp-2);
    border-radius: var(--radius-s);
    cursor: pointer;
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
</style>
