<script lang="ts">
  // Reaktionen auf eine Nachricht (#165, RFC 9078). Die Emoji sind Inhalt
  // (fremde Reaktionen als Text, keine Icons); der Knopf „Reagieren“ nutzt
  // ein eigenes SVG-Icon. Die Auswahl ist fest; der Kern prüft sie erneut.
  import { REACTIONS, type Reaction } from "./api";
  import { senderName } from "./format";
  import Icon from "./Icon.svelte";

  let {
    items = [],
    allowed = false,
    onReact,
  }: {
    items?: Reaction[];
    allowed?: boolean;
    /** Reaktion senden (Postausgang). */
    onReact?: (emoji: string) => Promise<void>;
  } = $props();

  let open = $state(false);
  let busy = $state(false);
  let error = $state("");
  let trigger = $state<HTMLButtonElement | null>(null);

  /** Gleiche Emoji zusammengefasst: Anzahl und Namen. */
  const groups = $derived.by(() => {
    const m = new Map<string, { emoji: string; names: string[]; own: boolean; pending: boolean }>();
    for (const r of items) {
      const g = m.get(r.emoji) ?? { emoji: r.emoji, names: [], own: false, pending: false };
      g.names.push(r.own ? "Du" : senderName(r.from) || r.from);
      g.own ||= r.own;
      g.pending ||= r.pending;
      m.set(r.emoji, g);
    }
    return [...m.values()];
  });
  const mine = $derived(items.find((r) => r.own)?.emoji ?? null);

  function label(emoji: string): string {
    return REACTIONS.find((r) => r.emoji === emoji)?.label ?? "Reaktion";
  }

  async function choose(emoji: string) {
    if (!onReact || busy) return;
    busy = true;
    error = "";
    try {
      await onReact(emoji);
      open = false;
      trigger?.focus();
    } catch (e) {
      error = typeof e === "string" ? e : "Die Reaktion konnte nicht gesendet werden.";
    } finally {
      busy = false;
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && open) {
      e.stopPropagation();
      open = false;
      trigger?.focus();
    }
  }
</script>

{#if groups.length > 0 || (allowed && onReact)}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="reactions" data-testid="reaktionen" {onkeydown}>
    {#if groups.length > 0}
      <ul class="list" aria-label="Reaktionen">
        {#each groups as g (g.emoji)}
          <li
            class="chip"
            class:own={g.own}
            title={`${label(g.emoji)}: ${g.names.join(", ")}${g.pending ? " (wird gesendet)" : ""}`}
            data-testid="reaktion"
          >
            <span class="emoji" aria-hidden="true">{g.emoji}</span>
            <span class="sr-only">{label(g.emoji)} von {g.names.join(", ")}{g.pending ? ", wird gesendet" : ""}</span>
            {#if g.names.length > 1}<span class="count" aria-hidden="true">{g.names.length}</span>{/if}
            {#if g.pending}<span class="pending" aria-hidden="true">…</span>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if allowed && onReact}
      <button
        bind:this={trigger}
        type="button"
        class="react"
        aria-expanded={open}
        aria-controls="reaktion-auswahl"
        title="Reagieren"
        onclick={() => {
          open = !open;
          error = "";
        }}
        data-testid="reagieren"
      ><Icon name="smile" size="s" /><span class="sr-only">Reagieren</span></button>
      {#if open}
        <div class="picker" id="reaktion-auswahl" role="group" aria-label="Reaktion wählen" data-testid="reaktion-auswahl">
          {#each REACTIONS as r (r.emoji)}
            <button
              type="button"
              class="pick"
              aria-label={r.label}
              aria-pressed={mine === r.emoji}
              title={r.label}
              disabled={busy}
              onclick={() => choose(r.emoji)}
              data-testid="reaktion-wahl"
            >{r.emoji}</button>
          {/each}
          <span class="hint">Geht als kurze Antwort an den Absender.</span>
        </div>
      {/if}
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
  </div>
{/if}

<style>
  .reactions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-s);
    line-height: 22px;
    padding: 0 8px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text);
    border: 1px solid transparent;
  }
  .chip.own {
    border-color: var(--accent);
  }
  .count,
  .pending {
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .react {
    all: unset;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    border-radius: var(--radius-pill);
    color: var(--text-2);
    cursor: pointer;
  }
  .react:hover,
  .react[aria-expanded="true"] {
    background: var(--bg-subtle);
    color: var(--text);
  }
  .react:focus-visible,
  .pick:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .picker {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px;
    padding: 2px 4px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
  }
  .pick {
    all: unset;
    font-size: var(--fs-l);
    line-height: 1;
    padding: 4px;
    border-radius: var(--radius-s);
    cursor: pointer;
    transition: transform 120ms ease;
  }
  .pick:hover:not(:disabled) {
    transform: scale(1.15);
  }
  .pick[aria-pressed="true"] {
    background: var(--bg-content);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .pick:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .hint {
    font-size: var(--fs-xs);
    color: var(--text-2);
    padding: 0 var(--sp-1);
  }
  .err {
    flex-basis: 100%;
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--danger);
  }
  @media (prefers-reduced-motion: reduce) {
    .pick {
      transition: none;
    }
    .pick:hover:not(:disabled) {
      transform: none;
    }
  }
</style>
