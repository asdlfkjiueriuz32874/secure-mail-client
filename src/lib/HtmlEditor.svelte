<script lang="ts">
  // WYSIWYG-Editor für HTML-Nachrichten (TipTap/ProseMirror).
  // - Das Schema erlaubt nur Absätze, Überschriften (H1–H3), Fett, Kursiv,
  //   Unterstrichen, Durchgestrichen, Listen, Zitate, Code und Links
  //   (http, https, mailto). Eingefügtes fremdes HTML wird beim Einfügen auf
  //   dieses Schema reduziert (ProseMirror liest es in einem inaktiven
  //   Dokument; Skripte laufen nicht, Bilder werden nicht geladen).
  // - Verbindlich bereinigt wird beim Senden und Speichern im Rust-Kern.
  // - `injectCSS` ist aus: Die Content-Security-Policy erlaubt keine
  //   eingebetteten Stylesheets; die nötigen Regeln stehen unten.
  import { onDestroy, onMount } from "svelte";
  import { Editor } from "@tiptap/core";
  import StarterKit from "@tiptap/starter-kit";
  import Icon from "./Icon.svelte";
  import { allowedHref, normalizeHref } from "./format";

  let {
    content,
    onchange,
    label = "Nachrichtentext",
    autofocus = false,
  }: {
    /** Anfangsinhalt (HTML). Spätere Änderungen von außen werden nicht übernommen. */
    content: string;
    /** Nach jeder Änderung: HTML und Textfassung. */
    onchange: (html: string, text: string) => void;
    label?: string;
    /** #163: Nach dem Anlegen den Cursor an den Anfang setzen (Antworten). */
    autofocus?: boolean;
  } = $props();

  let host: HTMLDivElement;
  let editor = $state<Editor | null>(null);
  // Zähler für Neuberechnung der Knopfzustände nach jeder Transaktion.
  let version = $state(0);

  onMount(() => {
    editor = new Editor({
      element: host,
      injectCSS: false,
      extensions: [
        StarterKit.configure({
          heading: { levels: [1, 2, 3] },
          codeBlock: false,
          link: {
            openOnClick: false,
            autolink: true,
            linkOnPaste: true,
            defaultProtocol: "https",
            protocols: ["mailto"],
            isAllowedUri: (url) => allowedHref(url),
            HTMLAttributes: { rel: "noopener noreferrer", target: null },
          },
        }),
      ],
      content,
      editorProps: {
        attributes: {
          class: "editor-body",
          role: "textbox",
          "aria-multiline": "true",
          "aria-label": label,
          "data-testid": "html-editor",
        },
      },
      onTransaction: () => {
        version++;
      },
      onUpdate: ({ editor: e }) => {
        onchange(e.getHTML(), e.getText({ blockSeparator: "\n\n" }));
      },
    });
    onchange(editor.getHTML(), editor.getText({ blockSeparator: "\n\n" }));
    if (autofocus) editor.commands.focus("start");
  });

  onDestroy(() => {
    editor?.destroy();
    editor = null;
  });

  type Cmd = {
    id: string;
    label: string;
    icon: string;
    run: (e: Editor) => void;
    active?: (e: Editor) => boolean;
    enabled?: (e: Editor) => boolean;
  };
  const commands: Cmd[] = [
    { id: "bold", label: "Fett", icon: "bold", run: (e) => e.chain().focus().toggleBold().run(), active: (e) => e.isActive("bold") },
    { id: "italic", label: "Kursiv", icon: "italic", run: (e) => e.chain().focus().toggleItalic().run(), active: (e) => e.isActive("italic") },
    { id: "underline", label: "Unterstrichen", icon: "underline", run: (e) => e.chain().focus().toggleUnderline().run(), active: (e) => e.isActive("underline") },
    { id: "h2", label: "Überschrift", icon: "heading", run: (e) => e.chain().focus().toggleHeading({ level: 2 }).run(), active: (e) => e.isActive("heading") },
    { id: "bullet", label: "Aufzählung", icon: "listBullet", run: (e) => e.chain().focus().toggleBulletList().run(), active: (e) => e.isActive("bulletList") },
    { id: "ordered", label: "Nummerierte Liste", icon: "listOrdered", run: (e) => e.chain().focus().toggleOrderedList().run(), active: (e) => e.isActive("orderedList") },
    { id: "quote", label: "Zitat", icon: "quote", run: (e) => e.chain().focus().toggleBlockquote().run(), active: (e) => e.isActive("blockquote") },
    { id: "link", label: "Link", icon: "link", run: () => openLink(), active: (e) => e.isActive("link") },
    { id: "undo", label: "Rückgängig", icon: "undo", run: (e) => e.chain().focus().undo().run(), enabled: (e) => e.can().undo() },
    { id: "redo", label: "Wiederholen", icon: "redo", run: (e) => e.chain().focus().redo().run(), enabled: (e) => e.can().redo() },
  ];

  // Zustände der Knöpfe (aria-pressed, deaktiviert).
  const states = $derived.by(() => {
    void version;
    const e = editor;
    return commands.map((c) => ({
      active: !!(e && c.active?.(e)),
      enabled: !!e && (c.enabled ? c.enabled(e) : true),
    }));
  });

  // Werkzeugleiste mit wanderndem Fokus (ARIA toolbar): Pfeiltasten,
  // Pos1/Ende; nur ein Knopf ist per Tab erreichbar.
  let focusIndex = $state(0);
  let toolbar: HTMLDivElement;
  function toolbarKey(ev: KeyboardEvent) {
    const n = commands.length;
    let i = focusIndex;
    if (ev.key === "ArrowRight") i = (i + 1) % n;
    else if (ev.key === "ArrowLeft") i = (i - 1 + n) % n;
    else if (ev.key === "Home") i = 0;
    else if (ev.key === "End") i = n - 1;
    else return;
    ev.preventDefault();
    focusIndex = i;
    toolbar.querySelectorAll<HTMLButtonElement>("button.tb")[i]?.focus();
  }

  // Link bearbeiten: eigenes Eingabefeld statt Browser-Dialog.
  let linkOpen = $state(false);
  let linkHref = $state("");
  let linkError = $state("");
  function openLink() {
    if (!editor) return;
    linkHref = (editor.getAttributes("link").href as string | undefined) ?? "";
    linkError = "";
    linkOpen = true;
  }
  function applyLink(ev: SubmitEvent) {
    ev.preventDefault();
    if (!editor) return;
    const href = normalizeHref(linkHref);
    if (!allowedHref(href)) {
      linkError = "Nur Adressen mit https://, http:// oder mailto: sind erlaubt.";
      return;
    }
    editor.chain().focus().extendMarkRange("link").setLink({ href }).run();
    linkOpen = false;
  }
  function removeLink() {
    editor?.chain().focus().extendMarkRange("link").unsetLink().run();
    linkOpen = false;
  }
  function linkKey(ev: KeyboardEvent) {
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      linkOpen = false;
      editor?.commands.focus();
    }
  }
</script>

<div class="wrap">
  <div class="toolbar" bind:this={toolbar} role="toolbar" aria-label="Formatierung" tabindex="-1" onkeydown={toolbarKey}>
    {#each commands as c, i (c.id)}
      {#if c.id === "undo"}<span class="sep" role="separator" aria-orientation="vertical"></span>{/if}
      <button
        type="button"
        class="tb"
        class:on={states[i]?.active}
        tabindex={i === focusIndex ? 0 : -1}
        aria-label={c.label}
        title={c.label}
        aria-pressed={c.active ? !!states[i]?.active : undefined}
        aria-disabled={!states[i]?.enabled}
        onclick={() => {
          focusIndex = i;
          // Gesperrte Knöpfe bleiben per Tastatur erreichbar (ARIA toolbar).
          if (editor && states[i]?.enabled) c.run(editor);
        }}
        data-testid={`fmt-${c.id}`}
      >
        <Icon name={c.icon} size="s" />
      </button>
    {/each}
  </div>
  {#if linkOpen}
    <form class="linkbar" onsubmit={applyLink} data-testid="link-form">
      <label class="sr-only" for="link-href">Link-Adresse</label>
      <!-- svelte-ignore a11y_autofocus -->
      <input id="link-href" bind:value={linkHref} onkeydown={linkKey} placeholder="https://example.org" autofocus data-testid="link-adresse" />
      <button type="submit" class="small">Übernehmen</button>
      {#if editor?.isActive("link")}
        <button type="button" class="small secondary" onclick={removeLink}>Link entfernen</button>
      {/if}
      <button type="button" class="small secondary" onclick={() => (linkOpen = false)}>Abbrechen</button>
      {#if linkError}<p class="error" role="alert">{linkError}</p>{/if}
    </form>
  {/if}
  <div class="host" bind:this={host}></div>
</div>

<style>
  .wrap {
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--bg-field);
    display: grid;
  }
  .wrap:focus-within {
    border-color: var(--focus);
  }
  /* #163: Pillenförmige Leiste genau auf der oberen Linie des Felds
     (halb darüber, halb darin), leicht grau. Das Feld rückt um die halbe
     Leistenhöhe nach unten, der Text beginnt unter der Leiste. */
  .wrap {
    --tb-h: 34px;
    position: relative;
    margin-top: calc(var(--tb-h) / 2);
  }
  .toolbar {
    position: absolute;
    top: 0;
    left: 50%;
    transform: translate(-50%, -50%);
    z-index: 2;
    display: flex;
    flex-wrap: nowrap;
    justify-content: center;
    gap: 2px;
    max-width: calc(100% - 2 * var(--sp-2));
    box-sizing: border-box;
    height: var(--tb-h);
    padding: 2px var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-pill);
    background: var(--bg-sidebar);
    overflow-x: auto;
  }
  .tb {
    all: unset;
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius-pill);
    color: var(--text);
    cursor: pointer;
  }
  .tb:hover:not([aria-disabled="true"]) {
    background: var(--bg-hover);
  }
  .tb.on {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tb[aria-disabled="true"] {
    color: var(--text-disabled);
    cursor: default;
  }
  .tb:focus-visible {
    outline: 2px solid var(--focus);
  }
  .sep {
    width: 1px;
    margin: 4px var(--sp-1);
    background: var(--line);
  }
  .linkbar {
    margin-top: calc(var(--tb-h) / 2);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2);
    border-bottom: 1px solid var(--line);
  }
  .linkbar input {
    flex: 1 1 220px;
  }
  .linkbar .error {
    flex-basis: 100%;
    margin: 0;
  }
  .linkbar + .host {
    padding-top: 0;
  }
  .host {
    padding-top: calc(var(--tb-h) / 2);
    min-height: 220px;
    max-height: 55vh;
    overflow: auto;
  }
  /* ProseMirror-Grundregeln (sonst per injectCSS eingefügt). */
  .host :global(.editor-body) {
    min-height: 220px;
    padding: var(--sp-2) var(--sp-3);
    outline: none;
    white-space: pre-wrap;
    word-wrap: break-word;
    font-variant-ligatures: none;
    line-height: var(--lh);
    color: var(--text);
  }
  .host :global(.editor-body p) {
    margin: 0 0 var(--sp-2);
  }
  .host :global(.editor-body h1),
  .host :global(.editor-body h2),
  .host :global(.editor-body h3) {
    margin: var(--sp-2) 0;
    line-height: 1.25;
  }
  .host :global(.editor-body h1) {
    font-size: var(--fs-xl, 1.5em);
  }
  .host :global(.editor-body h2) {
    font-size: var(--fs-l);
  }
  .host :global(.editor-body h3) {
    font-size: var(--fs-base);
  }
  .host :global(.editor-body blockquote) {
    margin: 0 0 var(--sp-2);
    padding-left: var(--sp-3);
    border-left: 3px solid var(--line-strong);
    color: var(--text-2);
  }
  .host :global(.editor-body ul),
  .host :global(.editor-body ol) {
    margin: 0 0 var(--sp-2);
    padding-left: var(--sp-5);
  }
  .host :global(.editor-body a) {
    color: var(--link);
  }
  .host :global(.editor-body code) {
    font-family: var(--font-mono, ui-monospace, monospace);
    background: var(--bg-subtle);
    border-radius: 3px;
    padding: 0 2px;
  }
  .host :global(.ProseMirror-hideselection *::selection) {
    background: transparent;
  }
  .host :global(.ProseMirror-gapcursor) {
    display: none;
    pointer-events: none;
    position: absolute;
  }
  .host :global(.ProseMirror-focused .ProseMirror-gapcursor) {
    display: block;
  }
</style>
