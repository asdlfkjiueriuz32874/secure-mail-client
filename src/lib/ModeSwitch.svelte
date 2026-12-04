<script lang="ts">
  // Umschalter Mail / Kalender / Kontakte oben in der Seitenleiste.
  // Tastatur: Pfeiltasten im Umschalter, global Strg/⌘ + 1/2/3.
  import Icon from "./Icon.svelte";

  export type Mode = "mail" | "calendar" | "contacts";

  let { mode, onmode }: { mode: Mode; onmode: (m: Mode) => void } = $props();

  const items: { id: Mode; label: string; icon: string }[] = [
    { id: "mail", label: "Mail", icon: "mail" },
    { id: "calendar", label: "Kalender", icon: "calendar" },
    { id: "contacts", label: "Kontakte", icon: "contacts" },
  ];

  function key(e: KeyboardEvent) {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const i = items.findIndex((x) => x.id === mode);
    const n = items[(i + (e.key === "ArrowRight" ? 1 : items.length - 1)) % items.length];
    if (!n) return;
    onmode(n.id);
    (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-mode="${n.id}"]`)?.focus();
  }
</script>

<div class="modes" role="tablist" aria-label="Bereich" tabindex="-1" onkeydown={key}>
  {#each items as it, i (it.id)}
    <button
      type="button"
      role="tab"
      aria-selected={mode === it.id}
      tabindex={mode === it.id ? 0 : -1}
      data-mode={it.id}
      title={`${it.label} (Strg/⌘ + ${i + 1})`}
      onclick={() => onmode(it.id)}
    >
      <Icon name={it.icon} size="s" />
      <span>{it.label}</span>
    </button>
  {/each}
</div>

<style>
  .modes {
    display: flex;
    gap: 2px;
    padding: 2px;
    margin: 0 var(--sp-2) var(--sp-2);
    border-radius: var(--radius-m);
    background: var(--bg-subtle);
    flex: none;
  }
  button {
    all: unset;
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 1px;
    min-height: 36px;
    border-radius: calc(var(--radius-m) - 2px);
    font-size: var(--fs-xs);
    color: var(--text);
    cursor: pointer;
  }
  button[aria-selected="true"] {
    background: var(--bg-content);
    box-shadow: var(--shadow-s);
    font-weight: 600;
  }
  button:focus-visible {
    outline: 2px solid var(--focus);
  }
</style>
