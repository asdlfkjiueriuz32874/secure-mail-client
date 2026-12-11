<script lang="ts">
  // Einstellungen → Kalender → Ansicht (#157): Standardansicht beim Öffnen
  // des Kalenders. Gespeichert im Tresor.
  import { onMount } from "svelte";
  import * as api from "./api";

  const VIEWS: { id: api.CalendarView; label: string }[] = [
    { id: "month", label: "Monat" },
    { id: "week", label: "Woche" },
    { id: "day", label: "Tag" },
  ];
  let view = $state<api.CalendarView | null>(null);
  let error = $state("");

  onMount(() => {
    api.calendarViewGet().then(
      (v) => (view = v ?? "month"),
      (e) => {
        view = "month";
        error = api.errorText(e);
      },
    );
  });

  async function choose(v: api.CalendarView) {
    const before = view;
    view = v;
    error = "";
    try {
      await api.calendarViewSet(v);
    } catch (e) {
      view = before;
      error = api.errorText(e);
    }
  }
</script>

<h2 id="kalender-ansicht-titel">Ansicht</h2>
<p class="hint" id="kalender-ansicht-hinweis">Der Kalender öffnet sich in dieser Ansicht. Im Kalender lässt sie sich jederzeit wechseln.</p>
<div class="views" role="radiogroup" aria-labelledby="kalender-ansicht-titel" aria-describedby="kalender-ansicht-hinweis">
  {#each VIEWS as v (v.id)}
    <label class="opt" class:sel={view === v.id}>
      <input
        type="radio"
        name="kalender-standardansicht"
        value={v.id}
        checked={view === v.id}
        disabled={view === null}
        onchange={() => choose(v.id)}
        data-testid={`kalender-ansicht-${v.id}`}
      />
      {v.label}
    </label>
  {/each}
</div>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-1);
  }
  .hint {
    margin: 0 0 var(--sp-2);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .views {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  .opt {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    padding: var(--sp-1) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
    color: var(--text);
    font-size: var(--fs-base);
    cursor: pointer;
  }
  .opt.sel {
    border-color: var(--accent);
  }
  .opt:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .error {
    margin: var(--sp-2) 0 0;
    color: var(--danger);
    font-size: var(--fs-s);
  }
</style>
