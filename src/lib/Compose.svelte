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
  let chosen = $state(false);
  let draftId = $state<number | null>(null);
  let lastSaved = $state("");
  $effect.pre(() => {
    to = initial.to;
    cc = initial.cc;
    bcc = initial.bcc;
    showBcc = initial.bcc.trim() !== "";
    subject = initial.subject;
    body = initial.body;
    draftId = initial.draftId;
    if (initial.encrypt !== null && initial.sign !== null) {
      // Fortgesetzter Entwurf: gespeicherte Wahl gilt.
      encrypt = initial.encrypt;
      sign = initial.sign;
      chosen = true;
    }
    if (initial.encrypted) encrypt = true;
    if (initial.draftId !== null) {
      // Unveränderter Entwurf wird nicht erneut gespeichert.
      lastSaved = JSON.stringify({ to, cc, bcc, subject, body, encrypt, sign });
    }
  });
  let busy = $state(false);
  let error = $state("");

  let check = $state<api.KeyCheck | null>(null);
  // Empfängerliste, zu der `check` gehört.
  let checkedFor = $state<string | null>(null);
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
        checkedFor = list.join("\n");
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
  const protectedReply = $derived(initial.encrypted);
  // Schlüsselstatus passt noch nicht zu den eingegebenen Empfängern.
  const stale = $derived(checkedFor !== recipients.join("\n"));
  // Entscheidung des Inhabers (AGENTS.md Abschn. 8): Fehlt ein Schlüssel,
  // geht die Nachricht an alle unverschlüsselt. Nicht bei Antworten auf
  // verschlüsselte Nachrichten; die bleiben gesperrt.
  const wantEncrypt = $derived(encrypt && !!check?.canEncrypt);
  const fallback = $derived(wantEncrypt && !protectedReply && problems.length > 0);
  const willEncrypt = $derived(protectedReply || (wantEncrypt && !fallback));
  const blocked = $derived(protectedReply && (problems.length > 0 || !check?.canEncrypt));

  // ------------------------------------------------ Entwurf (im Tresor)
  // Automatisch speichern, 1,5 s nach der letzten Änderung. Gespeichert wird
  // nur im Kern (verschlüsselte Datenbank), nie im Browser-Speicher.
  let closed = false;
  let saving: Promise<void> = Promise.resolve();
  let savedAt = $state<Date | null>(null);
  const fields = $derived<api.DraftFields>({ to, cc, bcc, subject, body, encrypt, sign });
  const snapshot = $derived(JSON.stringify(fields));
  const empty = $derived(!to.trim() && !cc.trim() && !bcc.trim() && !subject.trim() && !body.trim());

  function saveNow(): Promise<void> {
    const data = fields;
    const snap = snapshot;
    saving = saving.then(async () => {
      if (closed || snap === lastSaved) return;
      if (draftId === null && empty) return;
      try {
        draftId = await api.saveDraft(accountId, draftId, initial.replyTo, data);
        lastSaved = snap;
        savedAt = new Date();
      } catch (e) {
        error = api.errorText(e);
      }
    });
    return saving;
  }

  $effect(() => {
    void snapshot;
    const t = setTimeout(() => void saveNow(), 1500);
    return () => clearTimeout(t);
  });

  async function saveAndClose() {
    await saveNow();
    if (!error) {
      closed = true;
      onCancel();
    }
  }

  let confirmDiscard = $state(false);
  async function discard() {
    if (draftId === null && empty) {
      closed = true;
      onCancel();
      return;
    }
    if (!confirmDiscard) {
      confirmDiscard = true;
      return;
    }
    closed = true;
    await saving;
    try {
      if (draftId !== null) await api.deleteDraft(accountId, draftId);
      onCancel();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function send() {
    if (blocked || !check || stale) return;
    busy = true;
    error = "";
    // Keine weitere Speicherung; laufende abwarten, damit der Kern den
    // richtigen Entwurf entfernt.
    closed = true;
    await saving;
    try {
      await api.sendMessage(accountId, {
        to: splitRecipients(to),
        cc: splitRecipients(cc),
        bcc: splitRecipients(bcc),
        subject,
        body,
        replyTo: initial.replyTo,
        draftId,
        encrypt: willEncrypt,
        sign,
      });
      onDone();
    } catch (e) {
      error = api.errorText(e);
      closed = false; // Entwurf weiter speichern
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
      {#if blocked && problems.length > 0}
        <p class="error" role="alert" data-testid="gesperrt">
          Für {problems.length === 1 ? "einen Empfänger" : `${problems.length} Empfänger`} gibt es keinen gültigen Schlüssel.
          Eine Antwort auf eine verschlüsselte Nachricht wird nicht unverschlüsselt gesendet. Empfänger entfernen oder ihren Schlüssel importieren.
        </p>
      {:else if fallback}
        <p class="warning" role="status" data-testid="rueckfall">
          Kein gültiger Schlüssel für {problems.map((p) => p.email).join(", ")}.
          Die Nachricht wird deshalb an <strong>alle Empfänger unverschlüsselt</strong> gesendet{sign ? " (signiert)" : ""}.
        </p>
      {/if}
      {#if willEncrypt && splitRecipients(bcc).length > 0}
        <p class="hint">Jeder Bcc-Empfänger erhält eine eigene verschlüsselte Nachricht.</p>
      {/if}
    {:else if !encrypt}
      <p class="hint" data-testid="unverschluesselt">Die Nachricht wird unverschlüsselt gesendet{sign ? " und signiert" : ""}.</p>
    {/if}
  </fieldset>

  <div class="actions">
    <button type="submit" disabled={busy || blocked || !check || stale || recipients.length === 0}>
      {busy ? "Wird übergeben …" : willEncrypt ? "Verschlüsselt senden" : fallback ? "Unverschlüsselt senden" : "Senden"}
    </button>
    <button type="button" class="secondary" onclick={saveAndClose} disabled={busy} data-testid="entwurf-schliessen">
      Als Entwurf speichern
    </button>
    <button type="button" class="secondary" onclick={discard} disabled={busy} data-testid="verwerfen">
      {confirmDiscard ? "Entwurf endgültig löschen" : "Verwerfen"}
    </button>
    {#if savedAt}
      <span class="saved" data-testid="gespeichert">Entwurf gespeichert {savedAt.toLocaleTimeString("de-DE", { hour: "2-digit", minute: "2-digit" })}</span>
    {/if}
  </div>
  {#if confirmDiscard}
    <p class="hint">Der Entwurf wird aus dem Tresor gelöscht. Zum Bestätigen erneut auf „Entwurf endgültig löschen“ klicken.</p>
  {/if}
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
  .saved {
    align-self: center;
    font-size: 0.85rem;
    color: #4a5560;
  }
  .warning {
    margin: 0;
    padding: 0.4rem 0.6rem;
    border-left: 3px solid #b26a00;
    background: #fff6e5;
    color: #5a3a00;
  }
  .fpr {
    font-family: ui-monospace, monospace;
    color: #4a5560;
  }
</style>
