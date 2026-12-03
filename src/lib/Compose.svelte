<script lang="ts">
  import * as api from "./api";
  import { fingerprint, keyProblemLabel, splitRecipients, type ComposeDraft } from "./format";

  let {
    accountId,
    initial,
    onDone,
    onCancel,
  }: { accountId: string; initial: ComposeDraft; onDone: () => void; onCancel: () => void } = $props();

  // Formular arbeitet auf einer Kopie der Vorbelegung.
  let to = $state("");
  let cc = $state("");
  let bcc = $state("");
  let subject = $state("");
  let body = $state("");
  let showBcc = $state(false);
  // Schutz: Vorgabe aus den eigenen Schlüsseln, bis der Nutzer selbst wählt.
  let encrypt = $state(false);
  let sign = $state(false);
  $effect.pre(() => {
    to = initial.to;
    cc = initial.cc;
    subject = initial.subject;
    body = initial.body;
    if (initial.encrypted) encrypt = true;
  });
  let busy = $state(false);
  let error = $state("");

  let chosen = $state(false);
  let check = $state<api.KeyCheck | null>(null);
  let checking = 0;

  const recipients = $derived([...splitRecipients(to), ...splitRecipients(cc), ...splitRecipients(bcc)]);

  // Schlüsselstatus neu prüfen, sobald sich Empfänger ändern (gebündelt).
  $effect(() => {
    const list = recipients;
    const n = ++checking;
    const t = setTimeout(async () => {
      try {
        const c = await api.checkRecipients(accountId, list);
        if (n !== checking) return; // veraltetes Ergebnis
        check = c;
        if (!chosen) {
          encrypt = c.canEncrypt;
          sign = c.canSign;
        }
        if (initial.encrypted) encrypt = true;
      } catch (e) {
        if (n === checking) error = api.errorText(e);
      }
    }, 250);
    return () => clearTimeout(t);
  });

  const problems = $derived(check ? check.recipients.filter((r) => r.problem !== null) : []);
  const blocked = $derived(encrypt && (problems.length > 0 || !check?.canEncrypt));
  const protectedReply = $derived(initial.encrypted);

  async function send() {
    if (blocked || !check) return;
    busy = true;
    error = "";
    try {
      await api.sendMessage(accountId, {
        to: splitRecipients(to),
        cc: splitRecipients(cc),
        bcc: splitRecipients(bcc),
        subject,
        body,
        replyTo: initial.replyTo,
        encrypt: encrypt || protectedReply,
        sign,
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
  <h2>{initial.replyTo !== null ? "Antwort" : "Neue Nachricht"}</h2>
  <label>An <input bind:value={to} placeholder="name@example.org, …" /></label>
  <label>Cc <input bind:value={cc} /></label>
  {#if showBcc}
    <label>Bcc <input bind:value={bcc} /></label>
    <p class="hint">Bcc-Empfänger stehen nicht in der Nachricht und sind für andere Empfänger unsichtbar.</p>
  {:else}
    <button type="button" class="link" onclick={() => (showBcc = true)}>Bcc hinzufügen</button>
  {/if}
  <label>Betreff <input bind:value={subject} maxlength="500" /></label>
  <label>Text <textarea bind:value={body} rows="14"></textarea></label>

  <fieldset class="protection" data-testid="schutz">
    <legend>Schutz</legend>
    <label class="check">
      <input
        type="checkbox"
        bind:checked={encrypt}
        onchange={() => (chosen = true)}
        disabled={protectedReply || !check?.canEncrypt}
        data-testid="verschluesseln"
      />
      Verschlüsseln (OpenPGP)
    </label>
    <label class="check">
      <input
        type="checkbox"
        bind:checked={sign}
        onchange={() => (chosen = true)}
        disabled={!check?.canSign}
        data-testid="signieren"
      />
      Signieren
    </label>

    {#if check && !check.canEncrypt}
      <p class="hint">Für dieses Konto ist kein gültiger eigener Schlüssel vorhanden. Verschlüsseln und Signieren sind erst nach dem Import eines eigenen privaten Schlüssels möglich.</p>
    {/if}
    {#if protectedReply}
      <p class="hint" data-testid="schutzpflicht">Antwort auf eine verschlüsselte Nachricht: Sie wird nur verschlüsselt gesendet.</p>
    {/if}

    {#if encrypt && check}
      <ul class="keys" aria-label="Schlüssel der Empfänger">
        {#each check.recipients as r (r.email)}
          <li class:bad={r.problem !== null} data-testid="empfaenger-schluessel">
            <span>{r.email}</span>
            {#if r.problem}
              <strong>{keyProblemLabel[r.problem] ?? r.problem}</strong>
            {:else if r.fingerprint}
              <span class="fpr" title={fingerprint(r.fingerprint)}>Schlüssel …{fingerprint(r.fingerprint).slice(-9)}</span>
            {/if}
          </li>
        {/each}
      </ul>
      {#if problems.length > 0}
        <p class="error" role="alert" data-testid="gesperrt">
          Für {problems.length === 1 ? "einen Empfänger" : `${problems.length} Empfänger`} gibt es keinen gültigen Schlüssel.
          {#if protectedReply}
            Empfänger entfernen oder ihren Schlüssel importieren.
          {:else}
            Empfänger entfernen, Schlüssel importieren oder die Verschlüsselung ausdrücklich abschalten.
          {/if}
        </p>
      {/if}
      {#if splitRecipients(bcc).length > 0}
        <p class="hint">Jeder Bcc-Empfänger erhält eine eigene verschlüsselte Nachricht.</p>
      {/if}
    {:else if !encrypt}
      <p class="hint" data-testid="unverschluesselt">Die Nachricht wird unverschlüsselt gesendet{sign ? " und signiert" : ""}.</p>
    {/if}
  </fieldset>

  <div class="actions">
    <button type="submit" disabled={busy || blocked || !check || recipients.length === 0}>
      {busy ? "Wird übergeben …" : encrypt ? "Verschlüsselt senden" : "Senden"}
    </button>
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
  .protection {
    display: grid;
    gap: 0.3rem;
  }
  label.check {
    display: flex;
    gap: 0.4rem;
    align-items: center;
  }
  .keys {
    list-style: none;
    margin: 0;
    padding: 0;
    font-size: 0.9rem;
  }
  .keys li {
    display: flex;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.15rem 0;
  }
  .keys li.bad strong {
    color: #a3231b;
  }
  .fpr {
    font-family: ui-monospace, monospace;
    color: #4a5560;
  }
</style>
