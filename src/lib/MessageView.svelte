<script lang="ts">
  // Leseansicht. Sicherheitsregeln (Konzept Kap. 3):
  // - Inhalt nur als reiner Text (Svelte-Textknoten, kein {@html}).
  // - Links werden nicht anklickbar gemacht, externe Inhalte nie geladen.
  // - Statushinweise stehen außerhalb des Nachrichteninhalts in der App-Leiste.
  import type { ReadResult } from "./api";
  import { fullDate, size } from "./format";

  let {
    result,
    onReply,
    onReplyAll,
  }: { result: ReadResult; onReply?: () => void; onReplyAll?: () => void } = $props();
  const v = $derived(result.view);
</script>

{#if result.state === "too_large"}
  <p class="status" role="status">
    Diese Nachricht ist größer als 25 MB. Es wurden nur die Kopfzeilen geladen.
  </p>
{:else if result.state === "unparsable" || !v}
  <p class="status warn" role="status">Diese Nachricht kann nicht sicher gelesen werden.</p>
{:else}
  <article class="message">
    <header>
      {#if onReply || onReplyAll}
        <div class="tools">
          {#if onReply}<button type="button" class="secondary small" onclick={onReply}>Antworten</button>{/if}
          {#if onReplyAll}<button type="button" class="secondary small" onclick={onReplyAll}>Allen antworten</button>{/if}
        </div>
      {/if}
      <h2 class="subject">{v.subject || "(kein Betreff)"}</h2>
      <dl>
        <dt>Von</dt>
        <dd>{v.from || "(unbekannt)"}</dd>
        <dt>An</dt>
        <dd>{v.to}</dd>
        {#if v.cc}
          <dt>Cc</dt>
          <dd>{v.cc}</dd>
        {/if}
        <dt>Datum</dt>
        <dd>{fullDate(v.date)}</dd>
      </dl>
    </header>

    <!-- Statuszeile der App, nicht Teil des Nachrichteninhalts -->
    <div class="status" data-testid="status">
      Angezeigt als reiner Text.
      {#if v.fromHtml}Die Nachricht war HTML; Formatierung, Bilder und Skripte wurden entfernt.{/if}
      {#if v.truncated}Der Text wurde gekürzt.{/if}
    </div>

    {#if v.attachments.length > 0}
      <section class="attachments" aria-label="Anhänge">
        <h3>Anhänge ({v.attachments.length})</h3>
        <ul>
          {#each v.attachments as a (a.index)}
            <li><span class="name">{a.name}</span> <span class="meta">{a.mime} · {size(a.size)}</span></li>
          {/each}
        </ul>
      </section>
    {/if}

    <pre class="body" data-testid="body">{v.text}</pre>
  </article>
{/if}

<style>
  .message {
    display: grid;
    gap: 0.75rem;
  }
  .tools {
    display: flex;
    gap: 0.4rem;
    margin-bottom: 0.5rem;
  }
  .small {
    padding: 0.25rem 0.6rem;
    font-size: 0.85rem;
  }
  .subject {
    margin: 0 0 0.5rem;
    font-size: 1.15rem;
    overflow-wrap: anywhere;
  }
  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 0.15rem 0.75rem;
    margin: 0;
    font-size: 0.9rem;
  }
  dt {
    color: #6b737c;
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .status {
    font-size: 0.85rem;
    color: #3a4a5c;
    background: #eef3f9;
    border-left: 3px solid #1f5fbf;
    padding: 0.4rem 0.6rem;
    border-radius: 4px;
  }
  .status.warn {
    background: #fbeeee;
    border-left-color: #b3261e;
    color: #7a1f1a;
  }
  .attachments h3 {
    font-size: 0.95rem;
    margin: 0 0 0.25rem;
  }
  .attachments ul {
    margin: 0;
    padding-left: 1.1rem;
  }
  .attachments .meta {
    color: #6b737c;
    font-size: 0.85rem;
  }
  .attachments .name {
    overflow-wrap: anywhere;
  }
  .body {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: inherit;
    margin: 0;
    line-height: 1.55;
  }
</style>
