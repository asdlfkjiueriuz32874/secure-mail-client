<script lang="ts">
  import * as api from "./api";
  import { splitRecipients } from "./format";

  type Initial = { to: string; cc: string; subject: string; body: string; inReplyTo: string | null; references: string[] };
  let {
    accountId,
    initial,
    onDone,
    onCancel,
  }: { accountId: string; initial: Initial; onDone: () => void; onCancel: () => void } = $props();

  // Formular arbeitet auf einer Kopie der Vorbelegung.
  let to = $state("");
  let cc = $state("");
  let bcc = $state("");
  let subject = $state("");
  let body = $state("");
  let showBcc = $state(false);
  $effect.pre(() => {
    to = initial.to;
    cc = initial.cc;
    subject = initial.subject;
    body = initial.body;
  });
  let busy = $state(false);
  let error = $state("");

  async function send() {
    busy = true;
    error = "";
    try {
      await api.sendMessage(accountId, {
        to: splitRecipients(to),
        cc: splitRecipients(cc),
        bcc: splitRecipients(bcc),
        subject,
        body,
        inReplyTo: initial.inReplyTo,
        references: initial.references,
      });
      onDone();
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<form class="compose" onsubmit={(e) => { e.preventDefault(); send(); }}>
  <h2>{initial.inReplyTo ? "Antwort" : "Neue Nachricht"}</h2>
  <label>An <input bind:value={to} required placeholder="name@example.org, …" /></label>
  <label>Cc <input bind:value={cc} /></label>
  {#if showBcc}
    <label>Bcc <input bind:value={bcc} /></label>
    <p class="hint">Bcc-Empfänger stehen nicht in der Nachricht und sind für andere Empfänger unsichtbar.</p>
  {:else}
    <button type="button" class="link" onclick={() => (showBcc = true)}>Bcc hinzufügen</button>
  {/if}
  <label>Betreff <input bind:value={subject} maxlength="500" /></label>
  <label>Text <textarea bind:value={body} rows="14"></textarea></label>
  <p class="hint">Die Nachricht wird unverschlüsselt als reiner Text gesendet. Verschlüsselung (OpenPGP) folgt in der nächsten Etappe.</p>
  <div class="actions">
    <button type="submit" disabled={busy}>{busy ? "Wird übergeben …" : "Senden"}</button>
    <button type="button" class="secondary" onclick={onCancel} disabled={busy}>Verwerfen</button>
  </div>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</form>

<style>
  .compose {
    display: grid;
    gap: 0.6rem;
  }
  h2 {
    margin: 0;
  }
  textarea {
    font: inherit;
    padding: 0.5rem 0.6rem;
    border: 1px solid #c4cad1;
    border-radius: 6px;
    resize: vertical;
  }
  button.link {
    all: unset;
    color: #1f5fbf;
    cursor: pointer;
    font-size: 0.9rem;
    justify-self: start;
  }
</style>
