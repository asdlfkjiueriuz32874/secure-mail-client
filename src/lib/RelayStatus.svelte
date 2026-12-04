<script lang="ts">
  // Fußzeile: Zustand des WSS-Tunnels, immer sichtbar. Grün verbunden, rot
  // getrennt; der Text nennt den Zustand zusätzlich (nicht nur Farbe).
  // Getrennt heißt: keine Verbindungen, auch keine direkten.
  import { onMount } from "svelte";
  import * as api from "./api";

  let status = $state<api.RelayStatus | null>(null);

  const LABEL: Record<api.RelayState, string> = {
    off: "Ohne Relay",
    unknown: "Relay wird geprüft",
    connected: "Relay verbunden",
    disconnected: "Relay getrennt",
  };

  const title = $derived.by(() => {
    if (!status) return "";
    switch (status.state) {
      case "off":
        return "Kein Relay eingestellt: Verbindungen gehen direkt zum Server.";
      case "unknown":
        return "Der Relay wird geprüft.";
      case "connected":
        return "Alle Verbindungen laufen über den Relay.";
      case "disconnected":
        return `${status.error ?? "Relay nicht erreichbar."} Ohne Relay wird nicht direkt verbunden.`;
    }
  });

  onMount(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    api
      .relayStatus()
      .then((s) => (status = s))
      .catch(() => {});
    api
      .onRelayStatus((s) => (status = s))
      .then((f) => (gone ? f() : (stop = f)))
      .catch(() => {});
    return () => {
      gone = true;
      stop?.();
    };
  });
</script>

{#if status}
  <span class="relay {status.state}" role="status" title={title} data-testid="relay-status">
    <span class="dot" aria-hidden="true"></span>
    <span class="text">{LABEL[status.state]}</span>
  </span>
{:else}
  <span class="relay"></span>
{/if}

<style>
  .relay {
    flex: 1;
    min-width: 0;
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-2);
  }
  .connected .dot {
    background: var(--ok);
  }
  .disconnected .dot {
    background: var(--danger);
  }
  .disconnected .text {
    color: var(--danger);
  }
</style>
