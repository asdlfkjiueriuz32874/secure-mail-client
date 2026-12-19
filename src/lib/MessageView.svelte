<script lang="ts">
  // Leseansicht. Sicherheitsregeln (Konzept Kap. 3):
  // - Standard: Inhalt als reiner Text (Svelte-Textknoten, kein {@html}).
  // - HTML nur nach bewusster Wahl: vom Kern bereinigt, aus eigener Origin
  //   (`smc-html`, CSP mit sandbox) in einem <iframe sandbox> ohne Freigaben.
  //   Fremde Bilder nur auf Wunsch (lädt der Kern). Links sind im Inhalt
  //   nicht anklickbar; Ziele stehen außerhalb des Inhalts und werden erst
  //   nach Anzeige und Bestätigung geöffnet.
  // - Statushinweise (PGP, Signatur) stehen außerhalb des Nachrichteninhalts.
  import { untrack } from "svelte";
  import { isCalendarAttachment, type ExportResult, type HtmlView, type ReadResult } from "./api";
  import { addressOf, emailOf, fileBadge, fingerprint, fullDate, initials, senderName, size, splitRecipients } from "./format";
  import Icon from "./Icon.svelte";
  import Reaktionen from "./Reaktionen.svelte";
  import type { Reactions } from "./api";

  let {
    result,
    onExport,
    onSaveContact,
    onImportCalendar,
    onHtml,
    onOpenLink,
    onWriteTo,
    onAutocryptImport,
    htmlDefault = false,
    labels = [],
    onRemoveLabel,
    onOpen,
    answered = false,
    forwarded = false,
    reactions = null,
    onReact,
  }: {
    result: ReadResult;
    onExport?: (index: number) => Promise<ExportResult>;
    /** „Kontakt speichern“ für Absender oder Empfänger (Name, Adresse). */
    onSaveContact?: (name: string, email: string) => void;
    /** „Als Termin importieren“ für Kalenderanhänge. */
    onImportCalendar?: (index: number) => void;
    /** HTML-Fassung abgeschottet vorbereiten (Bilder nur auf Wunsch). */
    onHtml?: (loadImages: boolean) => Promise<HtmlView>;
    /** Link Nummer `number` einer Ansicht im Browser öffnen. */
    onOpenLink?: (token: string, number: number) => Promise<void>;
    /** mailto-Link: Schreibfenster an diese Adresse. */
    onWriteTo?: (address: string) => void;
    /** Autocrypt-Schlüssel der Nachricht übernehmen (nach Bestätigung). */
    onAutocryptImport?: () => Promise<void>;
    /** HTML-Fassung beim Öffnen automatisch zeigen (Feature 31; ohne
     *  fremde Bilder). Standard aus. */
    htmlDefault?: boolean;
    /** Labels der Nachricht (Feature 32): Name, Schlüsselwort, Farbe. */
    labels?: { keyword: string; name: string; color: string | null }[];
    /** Label von der Nachricht entfernen. */
    onRemoveLabel?: (keyword: string) => void;
    /** Anhang im Standardprogramm öffnen (#153; nach Bestätigung). */
    onOpen?: (index: number) => Promise<void>;
    /** Beantwortet bzw. weitergeleitet (#152). */
    answered?: boolean;
    forwarded?: boolean;
    /** Reaktionen (#165) und ob reagiert werden darf. */
    reactions?: Reactions | null;
    /** Mit einem Emoji reagieren (geht an den Absender). */
    onReact?: (emoji: string) => Promise<void>;
  } = $props();

  // Autocrypt: nur Anzeige; übernommen wird erst nach „Prüfen …“ und
  // „Übernehmen“.
  const ac = $derived(result.autocrypt ?? null);
  let acConfirm = $state(false);
  let acBusy = $state(false);
  let acDone = $state(false);
  async function acceptAutocrypt() {
    if (!onAutocryptImport) return;
    acBusy = true;
    htmlError = "";
    try {
      await onAutocryptImport();
      acDone = true;
    } catch (e) {
      htmlError = typeof e === "string" ? e : "Der Schlüssel konnte nicht übernommen werden.";
    } finally {
      acBusy = false;
      acConfirm = false;
    }
  }

  // Darstellung: Standard reiner Text; HTML nur nach bewusster Wahl, je
  // Nachricht (wird beim Wechsel der Nachricht zurückgesetzt).
  let mode = $state<"text" | "html">("text");
  let html = $state<HtmlView | null>(null);
  let htmlBusy = $state(false);
  let htmlError = $state("");
  let confirmLink = $state<number | null>(null);
  let lastResult: ReadResult | null = null;
  $effect.pre(() => {
    if (result !== lastResult) {
      lastResult = result;
      untrack(() => {
        mode = "text";
        html = null;
        htmlError = "";
        confirmLink = null;
        acConfirm = false;
        acDone = false;
        // Feature 31: auf Wunsch gleich die HTML-Ansicht (Bilder nie automatisch).
        if (htmlDefault && result.state === "ok" && result.view?.hasHtml && !result.crypto?.decryptError && onHtml) {
          void showHtml(false);
        }
      });
    }
  });

  async function showHtml(loadImages: boolean) {
    if (!onHtml) return;
    htmlBusy = true;
    htmlError = "";
    confirmLink = null;
    // Ergebnis nur für die Nachricht übernehmen, für die es angefordert wurde.
    const forResult = result;
    try {
      const view = await onHtml(loadImages);
      if (result !== forResult) return;
      html = view;
      mode = "html";
    } catch (e) {
      if (result !== forResult) return;
      htmlError = typeof e === "string" ? e : "Die HTML-Fassung kann nicht angezeigt werden.";
      mode = "text";
    } finally {
      htmlBusy = false;
    }
  }

  async function openLink(n: number) {
    if (!onOpenLink || !html?.token) return;
    htmlError = "";
    try {
      await onOpenLink(html.token, n);
    } catch (e) {
      htmlError = typeof e === "string" ? e : "Der Link konnte nicht geöffnet werden.";
    } finally {
      confirmLink = null;
    }
  }
  const v = $derived(result.view);
  const c = $derived(result.crypto ?? null);

  // Empfänger aufklappbar: zuerst höchstens zwei Namen.
  let showAll = $state(false);
  const recipients = $derived(v ? [...splitRecipients(v.to), ...splitRecipients(v.cc)] : []);

  // Speichern in zwei Schritten: erst Hinweis, dann ausdrückliche Bestätigung.
  // Bestätigung je Anhang: Speichern oder Öffnen (AGENTS.md §8).
  let confirm = $state<{ index: number; kind: "save" | "open" } | null>(null);
  let exportMsg = $state("");
  let exportErr = $state("");

  async function doExport(index: number) {
    if (!onExport) return;
    exportMsg = "";
    exportErr = "";
    try {
      const r = await onExport(index);
      exportMsg = r.saved && r.path ? `Gespeichert unter ${r.path}` : "Speichern abgebrochen.";
    } catch (e) {
      exportErr = typeof e === "string" ? e : "Speichern fehlgeschlagen.";
    } finally {
      confirm = null;
    }
  }

  async function doOpen(index: number) {
    if (!onOpen) return;
    exportMsg = "";
    exportErr = "";
    try {
      await onOpen(index);
      exportMsg = "Im Standardprogramm geöffnet.";
    } catch (e) {
      exportErr = typeof e === "string" ? e : "Öffnen fehlgeschlagen.";
    } finally {
      confirm = null;
    }
  }
</script>

{#if result.state === "too_large"}
  <p class="notice" role="status">Diese Nachricht ist größer als 25 MB. Es wurden nur die Kopfzeilen geladen.</p>
{:else if result.state === "unparsable" || !v}
  <p class="notice warn" role="status">Diese Nachricht kann nicht sicher gelesen werden.</p>
{:else}
  <article class="message">
    <!-- Statuszeile der App, nicht Teil des Nachrichteninhalts -->
    <div class="status" data-testid="status">
      {#if c?.encrypted && !c.decryptError}
        <span class="pill ok" data-testid="crypto-encrypted">
          <Icon name="lock" size="s" />Verschlüsselt (OpenPGP).{#if c.protectedSubject}{" "}Betreff geschützt.{/if}
        </span>
      {/if}
      {#if c?.decryptError}
        <span class="pill bad" data-testid="crypto-error"><Icon name="warning" size="s" />{c.decryptError}</span>
      {/if}
      {#each c?.signatures ?? [] as s, i (i)}
        {#if s.kind === "good" && s.senderMatches}
          <span class="pill ok" data-testid="sig-good" title={fingerprint(s.fingerprint)}>
            <Icon name="check" size="s" />Gültig signiert von {s.signer}
          </span>
        {:else if s.kind === "good"}
          <span class="pill warn" data-testid="sig-mismatch" title={fingerprint(s.fingerprint)}>
            <Icon name="warning" size="s" />Signatur gültig, aber der Schlüssel ({s.signer}) gehört nicht zur Absenderadresse.
          </span>
        {:else if s.kind === "unknownKey"}
          <span class="pill warn" data-testid="sig-unknown">
            <Icon name="warning" size="s" />Signiert mit einem unbekannten Schlüssel ({s.issuer}). Echtheit nicht prüfbar.
          </span>
        {:else}
          <span class="pill bad" data-testid="sig-bad"><Icon name="warning" size="s" />Signatur ungültig: {s.reason}</span>
        {/if}
      {/each}
      {#if c?.inlinePgp}
        <span class="pill" data-testid="inline-pgp">Inline-PGP</span>
      {/if}
      {#if c?.inlinePgp && c.inlineOutside}
        <span class="pill warn" data-testid="inline-aussen">
          <Icon name="warning" size="s" />Text außerhalb des geschützten Teils wurde ausgeblendet (nicht verschlüsselt bzw. nicht signiert).
        </span>
      {/if}
      {#if ac && !ac.known}
        {#if ac.otherKey}
          <span class="pill warn" data-testid="autocrypt-anderer">
            Autocrypt: {ac.email} bietet einen anderen Schlüssel an. Der vorhandene bleibt; bitte in den Einstellungen prüfen.
          </span>
        {:else if acDone}
          <span class="pill ok" data-testid="autocrypt-fertig">Schlüssel von {ac.email} übernommen.</span>
        {:else if onAutocryptImport}
          <span class="pill" data-testid="autocrypt-angebot">
            Autocrypt: {ac.email} bietet einen Schlüssel an
            {#if acConfirm}
              <span class="hint">Fingerabdruck {fingerprint(ac.fingerprint)} – übernehmen?</span>
              <button type="button" class="small" disabled={acBusy} onclick={acceptAutocrypt} data-testid="autocrypt-ja">Übernehmen</button>
              <button type="button" class="small secondary" onclick={() => (acConfirm = false)}>Abbrechen</button>
            {:else}
              <button type="button" class="small secondary" onclick={() => (acConfirm = true)} data-testid="autocrypt-pruefen">Prüfen …</button>
            {/if}
          </span>
        {/if}
      {/if}
      {#if !c?.decryptError && mode === "text"}
        <span class="plain">
          Angezeigt als reiner Text.
          {#if v.fromHtml}Die Nachricht war HTML; Formatierung, Bilder und Skripte wurden entfernt.{/if}
          {#if v.truncated}Der Text wurde gekürzt.{/if}
        </span>
      {:else if mode === "html" && html}
        <span class="plain" data-testid="html-status">
          HTML-Fassung, abgeschottet: ohne Skripte, Formulare und Netzzugriff. Links sind nicht anklickbar.
          {#if html.remoteImages > html.loadedImages}
            {html.remoteImages - html.loadedImages} fremde Bilder blockiert.
          {:else if html.loadedImages > 0}
            Fremde Bilder auf Wunsch geladen.
          {/if}
        </span>
      {/if}
      {#if !c?.decryptError && v.hasHtml && onHtml}
        <span class="modes" role="radiogroup" aria-label="Darstellung">
          <button
            type="button"
            role="radio"
            aria-checked={mode === "text"}
            class="mode"
            onclick={() => { mode = "text"; confirmLink = null; }}
            data-testid="ansicht-text"
          >Text</button>
          <button
            type="button"
            role="radio"
            aria-checked={mode === "html"}
            class="mode"
            disabled={htmlBusy}
            onclick={() => (html ? (mode = "html") : showHtml(false))}
            data-testid="ansicht-html"
          >HTML</button>
        </span>
      {/if}
      {#if mode === "html" && html && html.remoteImages > html.loadedImages}
        <button type="button" class="small secondary" disabled={htmlBusy} onclick={() => showHtml(true)} data-testid="bilder-laden">
          Bilder laden
        </button>
      {/if}
    </div>

    <header class="head">
      <div class="avatar" aria-hidden="true">{initials(v.from)}</div>
      <div class="who">
        {#if answered || forwarded}
          <p class="marks" data-testid="nachricht-markierung">
            {#if answered}<span><Icon name="reply" size="s" />Beantwortet</span>{/if}
            {#if forwarded}<span><Icon name="forward" size="s" />Weitergeleitet</span>{/if}
          </p>
        {/if}
        <div>
          <strong>{senderName(v.from)}</strong> <span class="addr">{emailOf(v.from)}</span>
          {#if onSaveContact && addressOf(v.from)}
            <button
              type="button"
              class="contactbtn"
              aria-label={`${senderName(v.from)} als Kontakt speichern`}
              title="Kontakt speichern"
              onclick={() => onSaveContact(senderName(v.from), addressOf(v.from))}
              data-testid="kontakt-absender"
            ><Icon name="userPlus" size="s" /></button>
          {/if}
        </div>
        {#if recipients.length > 0}
          <div class="rcpt">
            An:
            {#each showAll ? recipients : recipients.slice(0, 2) as r, i (i)}
              <span class="r">{r}{#if onSaveContact && addressOf(r)}<button
                    type="button"
                    class="contactbtn"
                    aria-label={`${senderName(r)} als Kontakt speichern`}
                    title="Kontakt speichern"
                    onclick={() => onSaveContact(senderName(r), addressOf(r))}
                    data-testid="kontakt-empfaenger"
                  ><Icon name="userPlus" size="s" /></button>{/if}</span>
            {/each}
            {#if recipients.length > 2}
              <button type="button" class="link" aria-expanded={showAll} onclick={() => (showAll = !showAll)}>
                {showAll ? "weniger" : `und ${recipients.length - 2} weitere`}
              </button>
            {/if}
          </div>
        {/if}
        {#if labels.length > 0}
          <ul class="mlabels" aria-label="Labels" data-testid="nachricht-labels">
            {#each labels as l (l.keyword)}
              <li class="mlabel" data-testid="nachricht-label">
                {#if l.color}<span class="ldot" style:--cal-color={l.color} aria-hidden="true"></span>{/if}
                <span>{l.name}</span>
                {#if onRemoveLabel}
                  <button
                    type="button"
                    class="lx"
                    aria-label={`Label ${l.name} entfernen`}
                    title="Label entfernen"
                    onclick={() => onRemoveLabel(l.keyword)}
                    data-testid="label-entfernen"
                  ><Icon name="close" size="s" /></button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </div>
      <time class="when">{fullDate(v.date)}</time>
    </header>

    <h1 class="subject">{v.subject || "(kein Betreff)"}</h1>
    {#if reactions}
      <Reaktionen items={reactions.items} allowed={reactions.allowed && !c?.decryptError} {onReact} />
    {/if}

    {#if htmlError}<p class="notice warn" role="alert">{htmlError}</p>{/if}
    {#if v.attachments.length > 0}
      <section class="attachments" aria-label="Anhänge" data-testid="anhangsleiste">
        <h2 class="sr-only">Anhänge ({v.attachments.length})</h2>
        <ul>
          {#each v.attachments as a (a.index)}
            <li class="card" data-testid="anhang">
              <span class="type t-{fileBadge(a.name, a.mime).toLowerCase()}" aria-hidden="true">{fileBadge(a.name, a.mime)}</span>
              <span class="meta" id={`anhang-${a.index}`} title={a.name}>
                <span class="name">{a.name}</span>
                <span class="sub">
                  {a.mime === "text/html" && a.name === "Nachricht.html" ? "HTML-Fassung als Datei" : size(a.size)}
                </span>
              </span>
              <span class="abtns">
                {#if onImportCalendar && isCalendarAttachment(a.name, a.mime)}
                  <button
                    type="button"
                    class="iconbtn"
                    title="Als Termin importieren"
                    aria-describedby={`anhang-${a.index}`}
                    onclick={() => onImportCalendar(a.index)}
                    data-testid="als-termin"
                  ><Icon name="calendarPlus" size="s" /><span class="sr-only">Als Termin importieren</span></button>
                {/if}
                {#if onOpen}
                  <button
                    type="button"
                    class="iconbtn"
                    title={a.openable ? "Im Standardprogramm öffnen …" : "Dieser Dateityp lässt sich nur speichern"}
                    aria-describedby={`anhang-${a.index}`}
                    disabled={!a.openable}
                    aria-expanded={confirm?.index === a.index && confirm.kind === "open"}
                    onclick={() => {
                      if (a.openable) confirm = { index: a.index, kind: "open" };
                    }}
                    data-testid="anhang-oeffnen"
                  ><Icon name="open" size="s" /><span class="sr-only">Öffnen …</span></button>
                {/if}
                {#if onExport}
                  <button
                    type="button"
                    class="iconbtn"
                    title="Speichern …"
                    aria-describedby={`anhang-${a.index}`}
                    aria-expanded={confirm?.index === a.index && confirm.kind === "save"}
                    onclick={() => (confirm = { index: a.index, kind: "save" })}
                    data-testid="anhang-speichern"
                  ><Icon name="download" size="s" /><span class="sr-only">Speichern …</span></button>
                {/if}
              </span>
              {#if confirm?.index === a.index && confirm.kind === "save" && onExport}
                <div class="confirm" role="alertdialog" aria-label="Anhang speichern">
                  <p>
                    Dieser Anhang wurde nicht auf Schadsoftware geprüft. Beim Speichern entsteht eine
                    unverschlüsselte Kopie außerhalb des Tresors. Öffne ihn nur, wenn du dem Absender vertraust.
                  </p>
                  <div class="actions">
                    <button type="button" class="small" onclick={() => doExport(a.index)}>Ungeprüft speichern …</button>
                    <button type="button" class="small secondary" onclick={() => (confirm = null)}>Abbrechen</button>
                  </div>
                </div>
              {:else if confirm?.index === a.index && confirm.kind === "open" && onOpen}
                <div class="confirm" role="alertdialog" aria-label="Anhang öffnen">
                  <p>
                    Dieser Anhang wurde nicht auf Schadsoftware geprüft. Zum Öffnen im Standardprogramm entsteht
                    eine unverschlüsselte Kopie in einem Ordner der App; sie wird beim Sperren und Beenden gelöscht.
                    Öffne ihn nur, wenn du dem Absender vertraust.
                  </p>
                  <div class="actions">
                    <button type="button" class="small" onclick={() => doOpen(a.index)} data-testid="anhang-oeffnen-ja">Ungeprüft öffnen</button>
                    <button type="button" class="small secondary" onclick={() => (confirm = null)}>Abbrechen</button>
                  </div>
                </div>
              {/if}
            </li>
          {/each}
        </ul>
        {#if exportMsg}<p class="info" role="status">{exportMsg}</p>{/if}
        {#if exportErr}<p class="error" role="alert">{exportErr}</p>{/if}
      </section>
    {/if}
    {#if !c?.decryptError && mode === "html" && html?.url && html.links.length > 0}
      <details class="links" data-testid="html-links" open={html.links.length <= 3}>
        <summary>Links in dieser Nachricht ({html.links.length})</summary>
        <ol>
          {#each html.links as l (l.number)}
            <li>
              <span class="num">[{l.number}]</span>
              <span class="ltext">{l.text || "(ohne Text)"}</span>
              <span class="target" data-testid="link-ziel">{l.href}</span>
              {#if l.mail}
                {#if onWriteTo}
                  <button type="button" class="small secondary" onclick={() => onWriteTo(l.mail!)}>E-Mail an {l.mail} …</button>
                {/if}
              {:else if confirmLink === l.number}
                <span class="confirm" role="group" aria-label="Link öffnen bestätigen">
                  <span class="hint">Im Browser öffnen: <strong>{l.href}</strong></span>
                  <button type="button" class="small" onclick={() => openLink(l.number)} data-testid="link-oeffnen-ja">Öffnen</button>
                  <button type="button" class="small secondary" onclick={() => (confirmLink = null)}>Abbrechen</button>
                </span>
              {:else if onOpenLink}
                <button type="button" class="small secondary" onclick={() => (confirmLink = l.number)} data-testid="link-oeffnen">Öffnen …</button>
              {/if}
            </li>
          {/each}
        </ol>
      </details>
    {/if}
    <!-- Feature 43: Nur der Inhalt scrollt; Kopf, Anhänge und Links stehen fest darüber. -->
    {#if !c?.decryptError && mode === "html" && html?.url}
      <div class="bodyarea html" data-testid="inhalt">
        <iframe
          class="htmlframe"
          src={html.url}
          sandbox=""
          referrerpolicy="no-referrer"
          title="HTML-Fassung der Nachricht (abgeschottet)"
          data-testid="html-rahmen"
        ></iframe>
      </div>
    {:else if !c?.decryptError}
      <div class="bodyarea" data-testid="inhalt">
        <pre class="body" data-testid="body">{v.text}</pre>
      </div>
    {/if}
  </article>
{/if}

<style>
  .mlabels {
    list-style: none;
    margin: var(--sp-1) 0 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
  }
  .mlabel {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-xs);
    line-height: 18px;
    padding: 0 4px 0 8px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text);
  }
  .mlabel .ldot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
    background: var(--cal-color);
  }
  .mlabel .lx {
    all: unset;
    display: inline-flex;
    border-radius: 50%;
    color: var(--text-2);
    cursor: pointer;
  }
  .mlabel .lx:hover {
    color: var(--text);
  }
  .mlabel .lx:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  /* Feature 43: Kopf, Betreff, Anhänge und Links stehen fest; nur der
     Inhalt (.bodyarea) scrollt. Der Lesebereich gibt die Höhe vor. */
  .message {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    /* Volle Breite der dritten Spalte (#169; vorher höchstens 820 px). */
    width: 100%;
    flex: 1 1 auto;
    min-height: 0;
  }
  .message > :global(*) {
    flex: none;
  }
  /* Beantwortet/Weitergeleitet (#152), oberhalb von „Von“. */
  .marks {
    display: flex;
    gap: var(--sp-3);
    margin: 0 0 2px;
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .marks span {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .message > .bodyarea {
    flex: 1 1 auto;
    min-height: 200px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .message > .bodyarea.html {
    display: flex;
    overflow: hidden;
  }
  .attachments,
  .links {
    max-height: 30vh;
    overflow-y: auto;
  }
  .attachments {
    padding-bottom: var(--sp-3);
    border-bottom: 1px solid var(--line);
  }
  .links summary {
    cursor: pointer;
    font-size: var(--fs-s);
    font-weight: 600;
    color: var(--text);
    padding: var(--sp-1) 0;
    border-radius: var(--radius-s);
  }
  .links summary:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .links[open] summary {
    margin-bottom: var(--sp-2);
  }
  .notice {
    color: var(--text-2);
    padding: var(--sp-3);
    border-radius: var(--radius-m);
    background: var(--bg-subtle);
  }
  .notice.warn {
    color: var(--danger);
    background: var(--danger-bg);
  }
  .status {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 24px;
    padding: 2px 10px;
    border-radius: var(--radius-pill);
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .pill.ok {
    color: var(--ok);
    background: var(--ok-bg);
  }
  .pill.warn {
    color: var(--warn);
    background: var(--warn-bg);
  }
  .pill.bad {
    color: var(--danger);
    background: var(--danger-bg);
  }
  .head {
    display: grid;
    grid-template-columns: 40px 1fr auto;
    gap: var(--sp-3);
    align-items: start;
    padding-bottom: var(--sp-4);
    border-bottom: 1px solid var(--line);
  }
  .avatar {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: var(--accent);
    color: var(--on-accent);
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 600;
    font-size: var(--fs-m);
  }
  .who {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .who strong {
    font-size: var(--fs-m);
  }
  .addr,
  .rcpt,
  .when {
    color: var(--text-2);
    font-size: var(--fs-s);
  }
  .rcpt {
    margin-top: 2px;
  }
  .subject {
    font-size: var(--fs-title);
    margin: 0;
    overflow-wrap: anywhere;
    letter-spacing: -0.01em;
  }
  .body {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: inherit;
    font-size: var(--fs-m);
    line-height: 1.55;
    margin: 0;
  }
  .modes {
    display: inline-flex;
    margin-left: auto;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    overflow: hidden;
  }
  .mode {
    background: none;
    border: none;
    border-radius: 0;
    padding: 2px var(--sp-3);
    font-size: var(--fs-s);
    color: var(--text);
    min-height: 0;
  }
  .mode[aria-checked="true"] {
    background: var(--accent);
    color: var(--on-accent);
  }
  .htmlframe {
    display: block;
    width: 100%;
    flex: 1 1 auto;
    min-height: 0;
    height: auto;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-m);
    /* Mails sind für hellen Hintergrund gestaltet (siehe html_view.rs). */
    background: var(--bg-content);
  }
  .links ol {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--sp-2);
  }
  .links li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-2);
    font-size: var(--fs-s);
  }
  .links .num {
    color: var(--text-2);
  }
  .links .target {
    color: var(--text-2);
    overflow-wrap: anywhere;
    flex: 1 1 200px;
  }
  .links .confirm {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    align-items: center;
    flex-basis: 100%;
  }
  .attachments ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  /* Kompakte Anhänge (#153): Kennung, Name/Größe, Symbolknöpfe. */
  .card {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) var(--sp-2);
    padding: var(--sp-1) var(--sp-1) var(--sp-1) var(--sp-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
    min-width: 0;
    max-width: 100%;
  }
  .abtns {
    display: inline-flex;
    gap: 2px;
    flex: none;
  }
  .iconbtn {
    all: unset;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border-radius: var(--radius-s);
    color: var(--text-2);
    cursor: pointer;
  }
  .iconbtn:hover:not(:disabled) {
    color: var(--accent);
    background: var(--bg-hover);
  }
  .iconbtn:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .iconbtn:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .iconbtn[aria-expanded="true"] {
    color: var(--accent);
    background: var(--bg-hover);
  }
  .type {
    width: 26px;
    height: 26px;
    flex: none;
    border-radius: 3px;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    padding-bottom: 3px;
    font-size: 7px;
    font-weight: 700;
    color: #fff; /* Dateityp-Kennungen: feste Farben, Weiß darauf ≥ 4,5:1 */
    background: #6e6e73;
  }
  .t-pdf {
    background: #c4372f;
  }
  .t-ics,
  .t-vcf {
    background: #3d6fb6;
  }
  .t-bild {
    background: #2f7d54;
  }
  .t-zip {
    background: #8a5300;
  }
  .meta {
    display: grid;
    flex: 1;
    min-width: 0;
    max-width: 220px;
    line-height: 1.25;
  }
  .name {
    font-size: var(--fs-s);
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub {
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .confirm {
    flex-basis: 100%;
    padding: var(--sp-2) var(--sp-3);
    border-left: 3px solid var(--warn);
    background: var(--warn-bg);
    border-radius: 0 var(--radius-s) var(--radius-s) 0;
    font-size: var(--fs-s);
  }
  .confirm p {
    margin: 0 0 var(--sp-2);
  }
  .r + .r::before {
    content: ", ";
  }
  .contactbtn {
    all: unset;
    display: inline-flex;
    align-items: center;
    vertical-align: middle;
    margin-left: var(--sp-1);
    padding: 2px;
    border-radius: var(--radius-s);
    color: var(--text-2);
    cursor: pointer;
  }
  .contactbtn:hover {
    color: var(--accent);
    background: var(--bg-hover);
  }
  .contactbtn:focus-visible {
    outline: 2px solid var(--focus);
  }
</style>
