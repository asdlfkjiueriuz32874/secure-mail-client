<script lang="ts">
  // #184: Lokale Obergrenze für Remote-Wipe. Ändern nur mit Master-Passwort.
  import { onMount } from "svelte";
  import * as api from "./api";

  const labels: Record<api.WipeLimit, string> = {
    all: "Alles einschließlich Tresor",
    managed: "Nur vom Relay bereitgestellte Konten",
    none: "Keine Fernlöschung",
  };
  let current = $state<api.WipeLimit | null>(null);
  let wanted = $state<api.WipeLimit>("all");
  let password = $state("");
  let busy = $state(false);
  let error = $state("");
  let info = $state("");

  onMount(() => {
    api.relayWipeLimitGet().then(
      (l) => {
        current = l;
        wanted = l;
      },
      () => (current = null),
    );
  });

  async function save(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = "";
    info = "";
    try {
      current = await api.relayWipeLimitSet(password, wanted);
      info = "Grenze gespeichert.";
    } catch (err) {
      error = api.errorText(err);
    } finally {
      password = "";
      busy = false;
    }
  }
</script>

{#if current}
  <form class="limit" onsubmit={save} data-testid="wipe-grenze">
    <label>Höchstens erlaubt
      <select bind:value={wanted} data-testid="wipe-grenze-wahl">
        {#each Object.entries(labels) as [v, l] (v)}
          <option value={v}>{l}</option>
        {/each}
      </select>
    </label>
    {#if wanted !== current}
      <label>Master-Passwort
        <input type="password" autocomplete="current-password" bind:value={password} required data-testid="wipe-grenze-passwort" />
      </label>
      <button type="submit" disabled={busy || !password} data-testid="wipe-grenze-speichern">Speichern</button>
    {/if}
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if info}<p class="info" role="status">{info}</p>{/if}
{/if}

<style>
  .limit {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-3);
    margin-bottom: var(--sp-2);
  }
  label {
    display: grid;
    gap: var(--sp-1);
  }
</style>
