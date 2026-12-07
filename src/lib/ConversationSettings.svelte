<script lang="ts">
  // Einstellungen → Darstellung → Konversationen (Feature 33).
  import { onMount } from "svelte";
  import * as api from "./api";
  import { conversation, loadConversation, setConversation, setConversationExpanded } from "./conversation.svelte";

  let error = $state("");
  onMount(() => void loadConversation());

  async function change(on: boolean) {
    error = "";
    try {
      await setConversation(on);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function changeExpanded(on: boolean) {
    error = "";
    try {
      await setConversationExpanded(on);
    } catch (e) {
      error = api.errorText(e);
    }
  }
</script>

<h2 id="konversationen-titel">Konversationen</h2>
<label class="row">
  <input
    type="checkbox"
    checked={conversation.on}
    onchange={(e) => change(e.currentTarget.checked)}
    aria-describedby="konversationen-hinweis"
    data-testid="konversationen"
  />
  Nachrichten als Konversation anzeigen
</label>
<p class="hint" id="konversationen-hinweis">
  Standard aus: Jede Nachricht ist ein eigener Eintrag. Eingeschaltet stehen Antworten eingeklappt unter der ersten
  Nachricht der Konversation (gruppiert über die Kopfzeilen References und In-Reply-To, je Ordner). Aufklappen per Klick
  auf den Pfeil oder mit <kbd>→</kbd>, zuklappen mit <kbd>←</kbd>. Suchtreffer bleiben einzeln.
</p>
<label class="row start">
  Konversationen anfangs
  <select
    value={conversation.expanded ? "open" : "closed"}
    disabled={!conversation.on}
    onchange={(e) => changeExpanded(e.currentTarget.value === "open")}
    aria-describedby="konversationen-start-hinweis"
    data-testid="konversationen-start"
  >
    <option value="closed">zugeklappt (nur erste Nachricht)</option>
    <option value="open">aufgeklappt (alle Antworten sichtbar)</option>
  </select>
</label>
<p class="hint" id="konversationen-start-hinweis">
  Gilt, wenn die Konversationsansicht eingeschaltet ist. Einzelne Konversationen lassen sich weiterhin per Hand auf- und
  zuklappen.
</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h2 {
    margin: 0 0 var(--sp-2);
  }
  .start {
    margin-top: var(--sp-3);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    font-size: var(--fs-base);
  }
</style>
