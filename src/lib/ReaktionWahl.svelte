<script lang="ts">
  // Knopf „Reagieren“ in der Werkzeugleiste (#171, vorher unter dem
  // Betreff): öffnet die feste Auswahl (wie Outlook). Der Kern prüft die
  // Wahl erneut und sendet über den Postausgang.
  import { REACTIONS } from "./api";
  import Icon from "./Icon.svelte";

  let {
    allowed = false,
    mine = null,
    disabled = false,
    onReact,
  }: {
    allowed?: boolean;
    /** Eigene aktuelle Reaktion (für aria-pressed). */
    mine?: string | null;
    disabled?: boolean;
    onReact?: (emoji: string) => Promise<void>;
  } = $props();

  let open = $state(false);
  let busy = $state(false);
  let error = $state("");
  let trigger = $state<HTMLButtonElement | null>(null);

  // Nicht mehr erlaubt (andere Nachricht): Auswahl schließen.
  $effect(() => {
    if (!allowed || disabled) open = false;
  });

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
      e.preventDefault();
      e.stopPropagation();
      open = false;
      trigger?.focus();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<span class="wrap" {onkeydown}>
  <button
    bind:this={trigger}
    type="button"
    class="iconbtn"
    aria-label="Reagieren"
    title={allowed ? "Reagieren" : "Reagieren (für diese Nachricht nicht möglich)"}
    aria-haspopup="true"
    aria-expanded={open}
    aria-controls="reaktion-auswahl-leiste"
    disabled={disabled || !allowed || !onReact}
    onclick={() => {
      open = !open;
      error = "";
    }}
    data-testid="reagieren-leiste"
  >
    <Icon name="smile" />
  </button>
  {#if open}
    <div class="picker" id="reaktion-auswahl-leiste" role="group" aria-label="Reaktion wählen" data-testid="reaktion-auswahl-leiste">
      <div class="row">
        {#each REACTIONS as r (r.emoji)}
          <button
            type="button"
            class="pick"
            aria-label={r.label}
            aria-pressed={mine === r.emoji}
            title={r.label}
            disabled={busy}
            onclick={() => choose(r.emoji)}
            data-testid="reaktion-wahl-leiste">{r.emoji}</button
          >
        {/each}
      </div>
      <span class="hint">Geht als kurze Antwort an den Absender.</span>
      {#if error}<p class="err" role="alert">{error}</p>{/if}
    </div>
  {/if}
</span>

<style>
  .wrap {
    position: relative;
    display: inline-flex;
  }
  .picker {
    position: absolute;
    top: calc(100% + 4px);
    right: 0;
    z-index: 40;
    display: grid;
    gap: var(--sp-1);
    padding: var(--sp-2);
    min-width: 220px;
    border-radius: var(--radius-m);
    background: var(--bg-content);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow-dialog);
  }
  .row {
    display: flex;
    gap: 2px;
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
  .pick:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .pick[aria-pressed="true"] {
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .pick:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .hint {
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .err {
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
