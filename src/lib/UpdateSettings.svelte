<script lang="ts">
  // Einstellungen → Sicherheit → Aktualisierung (Feature 28): Suche beim
  // Start ein/aus, Status, Neustart zum Installieren. Geprüft, geladen und
  // installiert wird ausschließlich im Rust-Kern.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { updateText } from "./update";

  let info = $state<api.UpdateInfo | null>(null);
  let error = $state("");
  let busy = $state(false);

  onMount(() => {
    api.updateStatus().then(
      (i) => (info = i),
      () => (info = null),
    );
    const off = api
      .onUpdate((status) => {
        if (info) info = { ...info, status };
      })
      .catch(() => null);
    return () => {
      void off.then((f) => f?.());
    };
  });

  async function setEnabled(v: boolean) {
    error = "";
    try {
      info = await api.updateSetEnabled(v);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function act(f: () => Promise<void>) {
    error = "";
    busy = true;
    try {
      await f();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  const text = $derived(info ? updateText(info.status) : "");
</script>

<h2 id="update-titel">Aktualisierung</h2>
{#if info}
  {#if info.status.state === "unsupported"}
    <p class="hint" data-testid="update-status">{text}</p>
  {:else}
    <label class="check">
      <input
        type="checkbox"
        checked={info.enabled}
        onchange={(e) => setEnabled(e.currentTarget.checked)}
        data-testid="update-beim-start"
      />
      Beim Start nach Updates suchen
    </label>
    <p class="hint">
      Die App fragt beim Start die Releases auf GitHub ab, lädt eine neuere Version im Hintergrund und prüft sie per
      SHA-256. Installiert wird erst beim nächsten Start. Unsignierte Prototyp-Builds.
    </p>
    {#if text}<p class="status" role="status" data-testid="update-status">{text}</p>{/if}
    {#if info.status.state === "ready"}
      <button type="button" disabled={busy} onclick={() => act(api.updateRestart)} data-testid="update-neustart">
        Jetzt neu starten
      </button>
    {:else if info.status.state === "manual"}
      <button type="button" disabled={busy} onclick={() => act(api.updateOpenPackage)} data-testid="update-paket">
        Paket öffnen
      </button>
    {/if}
  {/if}
{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
  .status {
    margin: var(--sp-2) 0;
    color: var(--text);
    font-size: var(--fs-base);
  }
</style>
