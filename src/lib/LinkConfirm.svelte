<script lang="ts">
  // #190: Zweistufiges Öffnen externer Links. Der Bestätigen-Knopf ist
  // derselbe Knopf wie „Öffnen …“ (gleiche Stelle, gleiche Größe); Hinweis,
  // Ziel und „Abbrechen“ stehen darunter. Nutzung als Teil einer
  // umbrechenden Flex-Zeile.
  import { tick } from "svelte";

  let {
    href,
    pending,
    onask,
    onconfirm,
    oncancel,
    askTestid,
    confirmTestid,
  }: {
    href: string;
    /** Bestätigung steht aus. */
    pending: boolean;
    onask: () => void;
    onconfirm: () => void;
    oncancel: () => void;
    askTestid: string;
    confirmTestid: string;
  } = $props();

  const hint = $props.id();
  let button = $state<HTMLButtonElement | null>(null);

  async function focusButton() {
    await tick();
    button?.focus();
  }

  function press() {
    if (pending) {
      onconfirm();
    } else {
      onask();
      // WebKit fokussiert Knöpfe beim Klicken nicht von selbst.
      void focusButton();
    }
  }

  function cancel() {
    oncancel();
    void focusButton();
  }
</script>

<!-- `display: contents`: Die Gruppe fasst Knopf und Hinweis zusammen, ohne
     den Knopf in der Zeile zu verschieben. -->
<span class="cell" role={pending ? "group" : undefined} aria-label={pending ? "Link öffnen bestätigen" : undefined}>
  <button
    bind:this={button}
    type="button"
    class="small go"
    class:secondary={!pending}
    onclick={press}
    aria-describedby={pending ? hint : undefined}
    data-testid={pending ? confirmTestid : askTestid}
  >{pending ? "Öffnen" : "Öffnen …"}</button>
  {#if pending}
    <span class="confirm">
      <span class="hint" id={hint}>Im Browser öffnen: <strong>{href}</strong></span>
      <button type="button" class="small secondary" onclick={cancel}>Abbrechen</button>
    </span>
  {/if}
</span>
<span class="sr-only" role="status">{pending ? `Zum Bestätigen erneut „Öffnen“ wählen. Ziel: ${href}` : ""}</span>

<style>
  .cell {
    display: contents;
  }
  /* Feste Breite: beide Beschriftungen belegen dieselbe Fläche. */
  .go {
    flex: none;
    width: 7.5em;
    text-align: center;
    white-space: nowrap;
  }
  .confirm {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
    flex-basis: 100%;
    min-width: 0;
  }
  .confirm .hint {
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
