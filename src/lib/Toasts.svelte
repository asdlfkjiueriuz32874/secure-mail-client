<script lang="ts">
  import { dismissToast, toasts } from "./toast.svelte";
</script>

<div class="toasts" role="status" aria-live="polite" data-testid="toasts">
  {#each toasts as t (t.id)}
    <div class="toast">
      <span>{t.text}</span>
      <button type="button" class="x" aria-label="Meldung schließen" onclick={() => dismissToast(t.id)}>×</button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    right: var(--sp-4);
    bottom: var(--sp-4);
    display: grid;
    gap: var(--sp-2);
    z-index: 40;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-m);
    background: var(--bg-content);
    color: var(--text);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow-dialog);
    pointer-events: auto;
  }
  .x {
    all: unset;
    cursor: pointer;
    color: var(--text-2);
    padding: 0 var(--sp-1);
  }
  .x:focus-visible {
    outline: 2px solid var(--focus);
    border-radius: var(--radius-s);
  }
</style>
