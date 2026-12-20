<script lang="ts">
  // Hinweis nach einem Remote-Wipe „managed“ (Feature 40): Die vom Relay
  // bereitgestellten Konten wurden auf Anweisung des Betreibers entfernt.
  // Muss bestätigt werden; danach lädt die Oberfläche die Konten neu.
  import { onMount } from "svelte";
  import type { WipeEvent } from "./api";

  let { wipe, onclose }: { wipe: WipeEvent; onclose: () => void } = $props();
  let ok = $state<HTMLButtonElement | null>(null);

  const n = (count: number, one: string, many: string) => (count === 1 ? `1 ${one}` : `${count} ${many}`);

  onMount(() => ok?.focus());

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      onclose();
    }
  }
</script>

<div class="backdrop" role="presentation">
  <div
    class="dialog"
    role="alertdialog"
    aria-modal="true"
    aria-labelledby="wipe-titel"
    aria-describedby="wipe-text"
    tabindex="-1"
    onkeydown={key}
    data-testid="wipe-hinweis"
  >
    <h2 id="wipe-titel">Konten entfernt</h2>
    <div id="wipe-text">
      <p>
        Der Betreiber deines Relay hat ein Remote-Wipe angewiesen. Die vom Relay bereitgestellten Konten wurden von
        diesem Gerät entfernt, samt Passwörtern im Schlüsselbund und lokalen Daten:
      </p>
      <ul>
        <li>{n(wipe.accounts, "Mailkonto", "Mailkonten")}</li>
        <li>{n(wipe.dav, "Konto für Kalender und Kontakte", "Konten für Kalender und Kontakte")}</li>
      </ul>
      {#if wipe.failed > 0}
        <p class="error" data-testid="wipe-fehler">
          {n(wipe.failed, "Konto konnte", "Konten konnten")} nicht entfernt werden. Jede Anweisung wird nur einmal
          ausgeführt; bitte das Konto selbst entfernen oder den Betreiber um eine neue Anweisung bitten.
        </p>
      {/if}
      <p class="hint">Selbst eingerichtete Konten sind unverändert. Das Protokoll steht unter Einstellungen → Relay.</p>
    </div>
    <div class="actions">
      <button type="button" bind:this={ok} onclick={onclose} data-testid="wipe-ok">Verstanden</button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-overlay);
    z-index: 40;
  }
  .dialog {
    width: min(460px, 92vw);
    padding: var(--sp-5);
    border-radius: var(--radius-l);
    background: var(--bg-content);
    box-shadow: var(--shadow-dialog);
    display: grid;
    gap: var(--sp-3);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }
  p,
  ul {
    margin: 0 0 var(--sp-2);
  }
  .hint {
    margin: 0;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
</style>
