<script lang="ts">
  // Einstellungen → Kalender → Arbeitszeit (#171): Beginn, Ende und
  // Arbeitstage. Außerhalb zeigt der Kalender die Zeit dunkler.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { fromTime, loadWorkHours, saveWorkHours, toTime, workHours } from "./workHours.svelte";

  const DAYS = [
    { n: 1, short: "Mo", name: "Montag" },
    { n: 2, short: "Di", name: "Dienstag" },
    { n: 3, short: "Mi", name: "Mittwoch" },
    { n: 4, short: "Do", name: "Donnerstag" },
    { n: 5, short: "Fr", name: "Freitag" },
    { n: 6, short: "Sa", name: "Samstag" },
    { n: 7, short: "So", name: "Sonntag" },
  ];

  let enabled = $state(true);
  let start = $state("08:00");
  let end = $state("17:00");
  let days = $state<number[]>([1, 2, 3, 4, 5]);
  let loaded = $state(false);
  let error = $state("");
  let saved = $state("");

  onMount(async () => {
    await loadWorkHours();
    const v = workHours.value;
    enabled = v.enabled;
    start = toTime(v.start);
    end = toTime(v.end);
    days = [...v.days];
    loaded = true;
  });

  function toggleDay(n: number) {
    days = days.includes(n) ? days.filter((d) => d !== n) : [...days, n].sort((a, b) => a - b);
    void save();
  }

  async function save() {
    error = "";
    saved = "";
    const s = fromTime(start);
    const e = fromTime(end);
    if (s === null || e === null || s >= e) {
      error = "Der Beginn muss vor dem Ende liegen.";
      return;
    }
    try {
      await saveWorkHours({ enabled, start: s, end: e, days });
      saved = "Gespeichert.";
    } catch (err) {
      error = api.errorText(err);
    }
  }
</script>

<h2 id="arbeitszeit-titel">Arbeitszeit</h2>
<p class="hint" id="arbeitszeit-hinweis">Zeit außerhalb der Arbeitszeit und arbeitsfreie Tage erscheinen im Kalender etwas dunkler.</p>
<div class="wh" role="group" aria-labelledby="arbeitszeit-titel" aria-describedby="arbeitszeit-hinweis" data-testid="arbeitszeit">
  <label class="check">
    <input type="checkbox" bind:checked={enabled} disabled={!loaded} onchange={() => void save()} data-testid="arbeitszeit-an" />
    Arbeitszeit im Kalender hervorheben
  </label>
  <div class="times">
    <label>Beginn
      <input type="time" step="900" bind:value={start} disabled={!loaded || !enabled} onchange={() => void save()} data-testid="arbeitszeit-beginn" />
    </label>
    <label>Ende
      <input type="time" step="900" bind:value={end} disabled={!loaded || !enabled} onchange={() => void save()} data-testid="arbeitszeit-ende" />
    </label>
  </div>
  <fieldset class="days" disabled={!loaded || !enabled}>
    <legend>Arbeitstage</legend>
    {#each DAYS as d (d.n)}
      <label class="day" title={d.name}>
        <input type="checkbox" checked={days.includes(d.n)} onchange={() => toggleDay(d.n)} aria-label={d.name} data-testid="arbeitstag" />
        <span aria-hidden="true">{d.short}</span>
      </label>
    {/each}
  </fieldset>
</div>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if saved}<p class="ok" role="status">{saved}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-1);
  }
  .hint {
    margin: 0 0 var(--sp-2);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .wh {
    display: grid;
    gap: var(--sp-2);
    font-size: var(--fs-base);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
  }
  .times {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
  }
  .times label {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
  }
  .days {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  .days legend {
    padding: 0;
    margin-bottom: var(--sp-1);
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .day {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .days:disabled,
  .times label:has(input:disabled) {
    opacity: 0.6;
  }
  .ok {
    margin: var(--sp-1) 0 0;
    color: var(--text-2);
    font-size: var(--fs-s);
  }
</style>
