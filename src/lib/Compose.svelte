<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import * as api from "./api";
  import {
    fingerprint,
    keyProblemLabel,
    moveRecipient,
    pickSender,
    recipientChip,
    senderKey,
    size as fmtSize,
    splitRecipients,
    textToHtml,
    type ComposeDraft,
  } from "./format";
  import HtmlEditor from "./HtmlEditor.svelte";
  import RecipientInput from "./RecipientInput.svelte";
  import Icon from "./Icon.svelte";
  import { DRAG_THRESHOLD } from "./messageDrag.svelte";

  let {
    accountId,
    initial,
    onDone,
    onCancel,
    onSaved,
  }: {
    accountId: string;
    initial: ComposeDraft;
    onDone: () => void;
    onCancel: () => void;
    /** #193: Server-Entwurf gespeichert (ohne Angabe: wie Abbrechen). */
    onSaved?: () => void;
  } = $props();

  // Formular arbeitet auf einer Kopie der Vorbelegung.
  let to = $state("");
  let cc = $state("");
  let bcc = $state("");
  let subject = $state("");
  let body = $state("");
  // Variante B: Cc und Bcc erst auf Wunsch (oder wenn schon belegt).
  let showCopies = $state(false);
  // Schutz: Vorgabe aus den eigenen Schlüsseln, bis der Nutzer selbst wählt.
  let encrypt = $state(false);
  let sign = $state(false);
  let chosen = $state(false);
  let draftId = $state<number | null>(null);
  // Eigene Anhänge: liegen im Tresor, hier nur Nummer, Name und Größe.
  let attachments = $state<{ id: number; name: string; mime: string; size: number }[]>([]);
  const MAX_ATTACH = 20 * 1024 * 1024;
  const attachTotal = $derived(attachments.reduce((n, a) => n + a.size, 0));
  let lastSaved = $state("");
  // Format je Nachricht: HTML (Standard) oder „Nur Text“. Im HTML-Modus hält
  // `body` die Textfassung des Editors (für Entwurfsliste und Leerprüfung);
  // die verbindliche Textfassung erzeugt der Kern aus dem bereinigten HTML.
  let format = $state<"html" | "text">("html");
  let html = $state("");
  let editorInit = $state("<p></p>");
  let editorKey = $state(0);
  // #163: Wo der Cursor beim Öffnen steht (einmalig, nicht nach „Nur Text“).
  let startIn = $state<"body" | "to" | null>(null);
  $effect.pre(() => {
    to = initial.to;
    cc = initial.cc;
    bcc = initial.bcc;
    showCopies = initial.bcc.trim() !== "" || initial.cc.trim() !== "";
    subject = initial.subject;
    body = initial.body;
    draftId = initial.draftId;
    attachments = [...(initial.attachments ?? [])];
    // Format und Editorinhalt nur aus der Vorbelegung, ohne Abhängigkeit
    // von späteren Eingaben (sonst setzt jede Änderung den Editor zurück).
    untrack(() => {
      if (initial.draftId !== null) {
        format = initial.html !== null ? "html" : "text";
        editorInit = initial.html ?? "<p></p>";
      } else {
        format = "html";
        // Antwort: leerer Absatz oben, darunter Einleitung und Zitat als
        // Blockzitat (aus dem Textteil der Originalnachricht, maskiert).
        // #163: Auch eine neue Nachricht mit Signatur beginnt mit einer
        // freien Zeile („\n\n-- \nSignatur“; textToHtml verwirft führende
        // Leerzeilen).
        editorInit =
          initial.replyTo !== null || initial.forwardOf !== null || /^\s*\n/.test(initial.body)
            ? `<p></p>${textToHtml(initial.body.trimStart())}`
            : textToHtml(initial.body);
      }
      // #163: Cursor-Start. Steht schon ein Empfänger fest (Antwort,
      // mailto-Link, Entwurf), oben im Text; sonst (neue Nachricht,
      // Weiterleitung) im Feld „An“.
      startIn = initial.to.trim() !== "" ? "body" : "to";
      html = format === "html" ? editorInit : "";
      editorKey++;
    });
    if (initial.encrypt !== null && initial.sign !== null) {
      // Fortgesetzter Entwurf: gespeicherte Wahl gilt.
      encrypt = initial.encrypt;
      sign = initial.sign;
      chosen = true;
    }
    if (initial.encrypted) encrypt = true;
    if (initial.draftId !== null) {
      // Unveränderter Entwurf wird nicht erneut gespeichert.
      // #193: Ohne `untrack` hinge dieser Effekt an jedem Feld und setzte bei
      // jeder Eingabe wieder den gespeicherten Stand ein.
      untrack(() => {
        lastSaved = JSON.stringify({
          to,
          cc,
          bcc,
          subject,
          body,
          encrypt,
          sign,
          html: format === "html" ? html : null,
          att: (initial.attachments ?? []).map((a) => a.id),
        });
      });
    }
  });
  let busy = $state(false);
  let error = $state("");
  let toInput = $state<{ focus: () => void } | null>(null);
  let textArea = $state<HTMLTextAreaElement | null>(null);
  $effect(() => {
    const where = startIn;
    if (where === null) return;
    void tick().then(() => {
      if (where === "to") toInput?.focus();
      else if (format === "text" && textArea) {
        textArea.focus();
        textArea.setSelectionRange(0, 0);
        textArea.scrollTop = 0;
      }
      // HTML: der Editor setzt den Cursor selbst (autofocus).
      startIn = null;
    });
  });

  // #152: Absender „Von“ aus allen Konten und Aliasen. Entwurf, Anhänge und
  // Bezug bleiben im Konto des Schreibfensters; gesendet wird über das Konto
  // der gewählten Adresse (der Kern prüft die Zuordnung).
  let senders = $state<api.Sender[]>([]);
  let fromKey = $state("");
  const from = $derived(senders.find((s) => senderKey(s) === fromKey) ?? null);
  const sendAccount = $derived(from?.accountId ?? accountId);
  const senderGroups = $derived.by(() => {
    const groups: { id: string; name: string; items: api.Sender[] }[] = [];
    for (const s of senders) {
      let g = groups.find((x) => x.id === s.accountId);
      if (!g) groups.push((g = { id: s.accountId, name: s.accountName, items: [] }));
      g.items.push(s);
    }
    return groups;
  });
  $effect(() => {
    const home = accountId;
    const hints = initial.fromHints ?? "";
    const isNew = initial.replyTo === null && initial.forwardOf === null && initial.draftId === null;
    let gone = false;
    api.sendersList().then(
      (r) => {
        if (gone || !r) return;
        senders = r.senders ?? [];
        const s = pickSender(senders, { account: home, hints, last: r.last, isNew });
        fromKey = s ? senderKey(s) : "";
      },
      () => {
        // Ohne Liste: Hauptadresse des Kontos (wie bisher).
      },
    );
    return () => {
      gone = true;
    };
  });

  let check = $state<api.KeyCheck | null>(null);
  // Einstellung „Automatisch verschlüsseln, wenn Schlüssel vorhanden“.
  let autoEncrypt = $state(true);
  // Anhänge der weitergeleiteten Nachricht mitsenden.
  let withAttachments = $state(true);
  api.cryptoPreferencesGet().then(
    (p) => {
      autoEncrypt = p.autoEncrypt;
      if (!chosen && check) encrypt = autoEncrypt && check.canEncrypt;
    },
    () => {},
  );
  // Empfängerliste, zu der `check` gehört.
  let checkedFor = $state<string | null>(null);
  let checking = 0;

  const recipients = $derived([...splitRecipients(to), ...splitRecipients(cc), ...splitRecipients(bcc)]);

  // Erneute Prüfung erzwingen (z. B. nach Übernahme eines Schlüssels).
  let recheck = $state(0);

  // Schlüsselstatus neu prüfen, sobald sich Empfänger ändern (gebündelt).
  $effect(() => {
    void recheck;
    const list = recipients;
    const n = ++checking;
    const t = setTimeout(async () => {
      try {
        const c = await api.checkRecipients(sendAccount, list);
        if (n !== checking) return; // veraltetes Ergebnis
        check = c;
        checkedFor = list.join("\n");
        if (!chosen) {
          encrypt = autoEncrypt && c.canEncrypt;
          sign = c.canSign;
        }
        if (initial.encrypted) encrypt = true;
      } catch (e) {
        if (n === checking) error = api.errorText(e);
      }
    }, 250);
    return () => clearTimeout(t);
  });

  // Fehlenden Schlüssel online suchen: nur auf Knopfdruck je Empfänger.
  let lookup = $state<Record<string, api.FoundKey[] | "laeuft" | string>>({});
  async function searchKey(email: string) {
    lookup = { ...lookup, [email]: "laeuft" };
    try {
      lookup = { ...lookup, [email]: await api.lookupKeys(email) };
    } catch (e) {
      lookup = { ...lookup, [email]: api.errorText(e) };
    }
  }
  async function takeKey(email: string, fpr: string) {
    try {
      await api.importFoundKey(fpr);
      const { [email]: _, ...rest } = lookup;
      lookup = rest;
      checkedFor = null;
      recheck++;
    } catch (e) {
      error = api.errorText(e);
    }
  }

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
  const fields = $derived<api.DraftFields>({ to, cc, bcc, subject, body, encrypt, sign, html: format === "html" ? html : null });

  function setFormat(next: "html" | "text") {
    if (next === format) return;
    if (next === "html") {
      editorInit = textToHtml(body);
      html = editorInit;
      editorKey++;
    }
    // Zu „Nur Text“: `body` hält bereits die Textfassung des Editors.
    format = next;
  }
  const snapshot = $derived(JSON.stringify({ ...fields, att: attachments.map((a) => a.id) }));
  const empty = $derived(
    !to.trim() && !cc.trim() && !bcc.trim() && !subject.trim() && !body.trim() && attachments.length === 0,
  );

  // #193: Server-Entwurf. Ohne eigene Änderung wird nichts zurückgeschrieben;
  // der Vergleichsstand entsteht, nachdem der Editor den Inhalt übernommen hat.
  const contentKey = $derived(
    JSON.stringify([to, cc, bcc, subject, body, format === "html" ? html : null, attachments.map((a) => a.id)]),
  );
  let opened: string | null = null;
  onMount(() => {
    if (initial.server) opened = contentKey;
  });
  // Ergebnisse nach Kontowechsel oder Sperren verfallen.
  let alive = true;
  onDestroy(() => (alive = false));

  let attaching = $state(false);
  // Hinweis zu abgelehnten Dateien (Duplikate, leer, zu groß).
  let attachNote = $state("");
  // Dateien werden gerade über das Fenster gezogen.
  let dragging = $state(false);

  /** Neue Anhänge übernehmen; Duplikate (gleicher Name und Größe) werden
   *  wieder entfernt und gemeldet. */
  async function addAttachments(neu: api.AttachmentRef[], errors: string[] = []) {
    const notes = [...errors];
    const seen = new Set(attachments.map((a) => `${a.name}\u0000${a.size}`));
    const keep: typeof attachments = [];
    for (const a of neu) {
      const key = `${a.name}\u0000${a.size}`;
      if (seen.has(key)) {
        notes.push(`${a.name}: ist bereits angehängt.`);
        api.removeAttachment(accountId, a.id).catch(() => {});
        continue;
      }
      seen.add(key);
      keep.push(a);
    }
    attachments = [...attachments, ...keep];
    attachNote = notes.join(" ");
  }

  async function attach() {
    attaching = true;
    error = "";
    attachNote = "";
    try {
      await addAttachments(await api.pickAttachments(accountId));
    } catch (e) {
      error = api.errorText(e);
    } finally {
      attaching = false;
    }
  }

  // Abgelegte Dateien: Das System meldet die Pfade dem Kern, der sie liest
  // und im Tresor ablegt; hier kommen nur Nummer, Name und Größe an.
  onMount(() => {
    const noop = () => {};
    api.setComposeDrop(accountId).catch(noop);
    const unlisten = [
      api.onAttachmentsDropped((e) => {
        dragging = false;
        if (e.accountId === accountId) void addAttachments(e.attachments, e.errors);
      }),
      api.onFileDrag((over) => (dragging = over)),
    ].map((p) => p.catch(() => noop));
    return () => {
      api.setComposeDrop(null).catch(noop);
      for (const u of unlisten) void u.then((f) => f());
    };
  });
  async function detach(id: number) {
    attachments = attachments.filter((a) => a.id !== id);
    try {
      await api.removeAttachment(accountId, id);
    } catch (e) {
      error = api.errorText(e);
    }
  }

  function saveNow(): Promise<void> {
    const data = fields;
    const snap = snapshot;
    const content = contentKey;
    const ids = attachments.map((a) => a.id);
    saving = saving.then(async () => {
      if (closed || snap === lastSaved) return;
      if (draftId === null && empty) return;
      if (initial.server && !chosen && content === opened) return;
      try {
        draftId = await api.saveDraft(accountId, draftId, initial.replyTo, data, initial.forwardOf, ids);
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
    if (initial.server) return saveToServer();
    await saveNow();
    if (!error) {
      closed = true;
      onCancel();
    }
  }

  /** #193: Neue Fassung in den Entwurfsordner des Servers; sendet nichts.
   *  Bei einem Fehler bleiben Original und Arbeitskopie erhalten. */
  async function saveToServer() {
    busy = true;
    error = "";
    attachNote = "";
    try {
      await saveNow();
      if (error || draftId === null) return;
      closed = true; // keine weitere Speicherung während des Hochladens
      await saving;
      await api.saveServerDraft(accountId, draftId, {
        to: splitRecipients(to),
        cc: splitRecipients(cc),
        bcc: splitRecipients(bcc),
        fromEmail: from && from.accountId === accountId ? from.email : null,
      });
      if (alive) (onSaved ?? onCancel)();
    } catch (e) {
      error = api.errorText(e);
      closed = false;
    } finally {
      busy = false;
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

  // ------------------------------------------- Empfänger verschieben (#191)
  type Field = "to" | "cc" | "bcc";
  const FIELD = { to: "An", cc: "Cc", bcc: "Bcc" } as const;
  const FIELDS: Field[] = ["to", "cc", "bcc"];
  const valueOf = (f: Field) => (f === "to" ? to : f === "cc" ? cc : bcc);
  function setValue(f: Field, v: string) {
    if (f === "to") to = v;
    else if (f === "cc") cc = v;
    else bcc = v;
  }
  let formEl = $state<HTMLFormElement | null>(null);
  let moveNote = $state("");

  async function moveChip(from: Field, index: number, entry: string, target: Field) {
    if (busy || from === target) return;
    const r = moveRecipient(valueOf(from), valueOf(target), index, entry);
    if (r === null) return;
    const name = recipientChip(entry).label;
    if (r === "duplicate") {
      moveNote = `${name} steht bereits in ${FIELD[target]}. Nichts verschoben.`;
      return;
    }
    setValue(from, r.from);
    setValue(target, r.to);
    if (target !== "to") showCopies = true;
    moveNote = `${name} nach ${FIELD[target]} verschoben.`;
    await tick();
    const chips = formEl?.querySelectorAll<HTMLElement>(`[data-recipient-field="${target}"] [data-chip]`);
    chips?.[chips.length - 1]?.focus();
  }

  // Ziehen mit Pointer-Ereignissen (Tauri fängt HTML5-Drag-&-Drop ab).
  type Press = { from: Field; index: number; entry: string; x: number; y: number; hadCopies: boolean };
  let press: Press | null = null;
  let chipDrag = $state<{ from: Field; index: number; label: string; x: number; y: number; over: Field | null } | null>(null);
  let swallowClick = false;

  function pressChip(e: PointerEvent, from: Field, index: number, entry: string) {
    if (busy || e.button !== 0 || (e.target as HTMLElement).closest(".chipx")) return;
    cancelChip();
    chipMenu = null;
    press = { from, index, entry, x: e.clientX, y: e.clientY, hadCopies: showCopies };
    document.addEventListener("selectstart", noSelect);
    window.addEventListener("pointermove", dragChip);
    window.addEventListener("pointerup", dropChip);
    window.addEventListener("pointercancel", cancelChip);
    window.addEventListener("keydown", escChip, true);
  }

  const noSelect = (e: Event) => e.preventDefault();

  function fieldAt(x: number, y: number): Field | null {
    const el = document.elementFromPoint?.(x, y)?.closest<HTMLElement>("[data-recipient-field]");
    return el && formEl?.contains(el) ? (el.dataset.recipientField as Field) : null;
  }

  function dragChip(e: PointerEvent) {
    if (!press) return;
    if (!chipDrag) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < DRAG_THRESHOLD) return;
      moveNote = "";
      showCopies = true; // Cc und Bcc als Ziele zeigen
      window.getSelection()?.removeAllRanges();
      document.documentElement.classList.add("msg-dragging");
    }
    chipDrag = {
      from: press.from,
      index: press.index,
      label: recipientChip(press.entry).label,
      x: e.clientX,
      y: e.clientY,
      over: fieldAt(e.clientX, e.clientY),
    };
  }

  function dropChip(e: PointerEvent) {
    const p = press;
    const dragging = chipDrag !== null;
    const target = dragging ? fieldAt(e.clientX, e.clientY) : null;
    if (dragging) {
      // Der folgende Klick gehört zum Ziehen, nicht zum Chip.
      swallowClick = true;
      setTimeout(() => (swallowClick = false), 0);
    }
    cancelChip();
    if (p && target) void moveChip(p.from, p.index, p.entry, target);
  }

  function hideEmptyCopies(p: Press) {
    if (!p.hadCopies && !cc.trim() && !bcc.trim()) showCopies = false;
  }

  function escChip(e: KeyboardEvent) {
    if (e.key === "Escape" && chipDrag) {
      e.preventDefault();
      e.stopPropagation();
      cancelChip();
    }
  }

  /** Abbrechen ohne Änderung (Esc, pointercancel, außerhalb, Sperren). */
  function cancelChip() {
    const p = press;
    const dragging = chipDrag !== null;
    press = null;
    chipDrag = null;
    if (p && dragging) hideEmptyCopies(p);
    document.removeEventListener("selectstart", noSelect);
    document.documentElement.classList.remove("msg-dragging");
    window.removeEventListener("pointermove", dragChip);
    window.removeEventListener("pointerup", dropChip);
    window.removeEventListener("pointercancel", cancelChip);
    window.removeEventListener("keydown", escChip, true);
  }
  onDestroy(cancelChip);

  // Kontextmenü „Verschieben nach“ (auch per Tastatur).
  let chipMenu = $state<{ from: Field; index: number; entry: string; x: number; y: number; el: HTMLElement } | null>(null);
  let chipMenuEl = $state<HTMLDivElement | null>(null);

  function openChipMenu(from: Field, index: number, entry: string, el: HTMLElement) {
    if (busy || swallowClick) return;
    const r = el.getBoundingClientRect();
    chipMenu = { from, index, entry, x: Math.min(r.left, window.innerWidth - 190), y: r.bottom + 4, el };
    void tick().then(() => chipMenuEl?.querySelector<HTMLElement>('[role="menuitem"]')?.focus());
  }

  function closeChipMenu(refocus: boolean) {
    const el = chipMenu?.el;
    chipMenu = null;
    if (refocus) el?.focus();
  }

  function chooseField(target: Field) {
    const m = chipMenu;
    chipMenu = null;
    if (m) void moveChip(m.from, m.index, m.entry, target);
  }

  function chipMenuKey(e: KeyboardEvent) {
    const items = [...(chipMenuEl?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [])];
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      e.stopPropagation();
      closeChipMenu(true);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      items[e.key === "Home" ? 0 : items.length - 1]?.focus();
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
        html: format === "html" ? html : null,
        forwardOf: initial.forwardOf,
        forwardAttachments: initial.forwardOf !== null && withAttachments,
        attachmentIds: attachments.map((a) => a.id),
        fromAccount: from?.accountId ?? null,
        fromEmail: from?.email ?? null,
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

<svelte:window
  onpointerdown={(e) => {
    if (chipMenu && !chipMenuEl?.contains(e.target as Node)) closeChipMenu(false);
  }}
  onblur={() => {
    cancelChip();
    closeChipMenu(false);
  }}
  onresize={() => closeChipMenu(false)}
/>

<form class="compose" bind:this={formEl} onsubmit={(e) => { e.preventDefault(); send(); }}>
  <div class="headrow">
    <h2>{initial.server ? "Entwurf bearbeiten" : initial.replyTo !== null ? "Antwort" : initial.forwardOf !== null ? "Weiterleiten" : "Neue Nachricht"}</h2>
    <div class="headactions">
      {#if savedAt}
        <span class="saved" data-testid="gespeichert">Entwurf gespeichert {savedAt.toLocaleTimeString("de-DE", { hour: "2-digit", minute: "2-digit" })}</span>
      {/if}
      <button type="button" class="secondary small" onclick={discard} disabled={busy} data-testid="verwerfen">
        {initial.server
          ? confirmDiscard
            ? "Änderungen endgültig verwerfen"
            : "Änderungen verwerfen"
          : confirmDiscard
            ? "Entwurf endgültig löschen"
            : "Verwerfen"}
      </button>
      <button type="button" class="secondary small" onclick={saveAndClose} disabled={busy} data-testid="entwurf-schliessen">
        {busy && initial.server ? "Wird gespeichert …" : "Als Entwurf speichern"}
      </button>
      <button
        type="submit"
        class="sendbtn"
        disabled={busy || blocked || !check || stale || recipients.length === 0 || attachTotal > MAX_ATTACH}
        data-testid="senden"
      >
        <Icon name="sent" size="s" />
        {busy ? "Wird übergeben …" : willEncrypt ? "Verschlüsselt senden" : fallback ? "Unverschlüsselt senden" : "Senden"}
      </button>
    </div>
  </div>
  {#if confirmDiscard}
    <p class="hint">
      {initial.server
        ? "Die Änderungen werden verworfen; der Entwurf auf dem Server bleibt unverändert. Zum Bestätigen erneut auf „Änderungen endgültig verwerfen“ klicken."
        : "Der Entwurf wird aus dem Tresor gelöscht. Zum Bestätigen erneut auf „Entwurf endgültig löschen“ klicken."}
    </p>
  {/if}

  <div class="fields">
    {#if senders.length > 0}
      <div class="fromrow">
        <label for="von" class="inline">Von</label>
        <select id="von" bind:value={fromKey} data-testid="feld-von" aria-describedby={from && from.accountId !== accountId ? "von-hinweis" : undefined}>
          {#each senderGroups as g (g.id)}
            <optgroup label={g.name}>
              {#each g.items as s (senderKey(s))}
                <option value={senderKey(s)}>{s.name} &lt;{s.email}&gt;{s.alias ? " (Alias)" : ""}</option>
              {/each}
            </optgroup>
          {/each}
        </select>
      </div>
      {#if from && from.accountId !== accountId}
        <p class="fromhint" id="von-hinweis" data-testid="von-hinweis">
          Gesendet über das Konto „{from.accountName}“; die Kopie liegt dort in „Gesendet“.
        </p>
      {/if}
    {/if}
    <RecipientInput
      bind:this={toInput}
      label="An"
      bind:value={to}
      placeholder="name@example.org"
      testid="feld-an"
      chips
      field="to"
      onchippress={(e, i, entry) => pressChip(e, "to", i, entry)}
      onchipmenu={(i, entry, el) => openChipMenu("to", i, entry, el)}
      dragged={chipDrag?.from === "to" ? chipDrag.index : null}
      dropping={chipDrag ? (chipDrag.over === "to" ? "over" : "possible") : null}
    >
      {#snippet trailing()}
        <button
          type="button"
          class="copies"
          aria-expanded={showCopies}
          onclick={() => (showCopies = !showCopies || cc.trim() !== "" || bcc.trim() !== "")}
          data-testid="cc-bcc"
        >Cc/Bcc</button>
      {/snippet}
    </RecipientInput>
    {#if showCopies}
      <RecipientInput
        label="Cc"
        bind:value={cc}
        testid="feld-cc"
        chips
        field="cc"
        onchippress={(e, i, entry) => pressChip(e, "cc", i, entry)}
        onchipmenu={(i, entry, el) => openChipMenu("cc", i, entry, el)}
        dragged={chipDrag?.from === "cc" ? chipDrag.index : null}
        dropping={chipDrag ? (chipDrag.over === "cc" ? "over" : "possible") : null}
      />
      <RecipientInput
        label="Bcc"
        bind:value={bcc}
        testid="feld-bcc"
        chips
        field="bcc"
        onchippress={(e, i, entry) => pressChip(e, "bcc", i, entry)}
        onchipmenu={(i, entry, el) => openChipMenu("bcc", i, entry, el)}
        dragged={chipDrag?.from === "bcc" ? chipDrag.index : null}
        dropping={chipDrag ? (chipDrag.over === "bcc" ? "over" : "possible") : null}
      />
    {/if}
    <div class="subjectrow">
      <label for="betreff" class="inline">Betreff</label>
      <input id="betreff" bind:value={subject} maxlength="500" data-testid="betreff" />
      <!-- Status, wie die Nachricht gesendet wird (außerhalb des Inhalts). -->
      <span
        class="lockpill"
        class:on={willEncrypt && !blocked}
        role="status"
        aria-label={blocked
          ? "Senden gesperrt: Diese Nachricht darf nur verschlüsselt gesendet werden"
          : willEncrypt
            ? "Nachricht wird verschlüsselt gesendet"
            : "Nachricht wird unverschlüsselt gesendet"}
        data-testid="schloss-status"
      >
        <Icon name={willEncrypt ? "lock" : "unlock"} size="s" />
        {blocked ? "Gesperrt" : willEncrypt ? "Verschlüsselt" : "Unverschlüsselt"}
      </span>
    </div>
  </div>
  <p class="hint movenote" role="status" data-testid="empfaenger-hinweis">{moveNote}</p>
  {#if chipMenu}
    <div
      class="ctxmenu chipmenu"
      role="menu"
      tabindex="-1"
      aria-label="Verschieben nach"
      style:left="{chipMenu.x}px"
      style:top="{chipMenu.y}px"
      bind:this={chipMenuEl}
      onkeydown={chipMenuKey}
      data-testid="chip-menue"
    >
      <span class="menutitle" aria-hidden="true">Verschieben nach</span>
      {#each FIELDS.filter((f) => f !== chipMenu!.from) as f (f)}
        <button type="button" role="menuitem" tabindex="-1" onclick={() => chooseField(f)}>{FIELD[f]}</button>
      {/each}
    </div>
  {/if}
  {#if chipDrag}
    <div class="dragghost" aria-hidden="true" style:left="{chipDrag.x + 12}px" style:top="{chipDrag.y + 12}px">
      <Icon name="user" size="s" />{chipDrag.label}
    </div>
  {/if}
  {#if showCopies && bcc.trim() !== ""}
    <p class="hint">Bcc-Empfänger stehen nicht in der Nachricht und sind für andere Empfänger unsichtbar.</p>
  {/if}

  {#if format === "html"}
    {#key editorKey}
      <HtmlEditor
        content={editorInit}
        autofocus={startIn === "body"}
        onchange={(h, t) => {
          html = h;
          body = t;
        }}
      />
    {/key}
  {:else}
    <textarea bind:this={textArea} bind:value={body} rows="14" aria-label="Text" data-testid="text-eingabe"></textarea>
  {/if}
  <!-- Unter dem Textbereich (Rückmeldung Andreas, Issue #89). -->
  <label class="check plainswitch" data-testid="nur-text-zeile">
    <input
      type="checkbox"
      checked={format === "text"}
      onchange={(e) => setFormat(e.currentTarget.checked ? "text" : "html")}
      data-testid="nur-text"
    />
    Nur Text
  </label>

  {#if initial.forwardOf !== null}
    <div class="fwd" data-testid="weiterleitung-anhaenge">
      {#if initial.forwardAttachments.length > 0}
        <label class="check">
          <input type="checkbox" bind:checked={withAttachments} data-testid="anhaenge-mitsenden" />
          Anhänge mitsenden ({initial.forwardAttachments.length}):
          {initial.forwardAttachments.map((a) => a.name).join(", ")}
        </label>
      {:else if initial.draftId !== null}
        <label class="check">
          <input type="checkbox" bind:checked={withAttachments} data-testid="anhaenge-mitsenden" />
          Anhänge der weitergeleiteten Nachricht mitsenden
        </label>
      {/if}
    </div>
  {/if}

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
      <p class="hint" data-testid="schutzpflicht">
        {#if initial.server}
          Geschützter Entwurf: Er wird nur verschlüsselt gesendet und nur verschlüsselt auf dem Server gespeichert.
        {:else}
          {initial.forwardOf !== null ? "Weiterleitung" : "Antwort auf"} einer verschlüsselten Nachricht: Sie wird nur verschlüsselt gesendet.
        {/if}
      </p>
    {/if}

    {#if encrypt && check}
      <ul class="keys" aria-label="Schlüssel der Empfänger">
        {#each check.recipients as r (r.email)}
          <li class:bad={r.problem !== null} data-testid="empfaenger-schluessel">
            <span>{r.email}</span>
            {#if r.problem}
              <strong>{keyProblemLabel[r.problem] ?? r.problem}</strong>
              {#if r.problem === "missing" && lookup[r.email] === undefined}
                <button type="button" class="link" onclick={() => searchKey(r.email)} data-testid="online-suchen">Online suchen</button>
              {/if}
            {:else if r.fingerprint}
              <span class="fpr" title={fingerprint(r.fingerprint)}>Schlüssel …{fingerprint(r.fingerprint).slice(-9)}</span>
            {/if}
          </li>
        {/each}
      </ul>
      {#each Object.entries(lookup) as [email, res] (email)}
        <div class="found" data-testid="suche-ergebnis">
          {#if res === "laeuft"}
            <span class="hint">Suche Schlüssel für {email} …</span>
          {:else if typeof res === "string"}
            <span class="error">{email}: {res}</span>
          {:else if res.length === 0}
            <span class="hint">Für {email} wurde online kein Schlüssel gefunden.</span>
          {:else}
            {#each res as k (k.fingerprint)}
              <div>
                <span>{k.userIds[0] ?? email}</span>
                <code class="fpr">{fingerprint(k.fingerprint)}</code>
                {#if k.status === "valid" && k.canEncrypt}
                  <button type="button" class="small secondary" onclick={() => takeKey(email, k.fingerprint)}>Übernehmen</button>
                {:else}
                  <span class="hint">nicht nutzbar: {k.problems.join(" ")}</span>
                {/if}
              </div>
            {/each}
            <span class="hint">Fingerabdruck vor dem Übernehmen mit dem Empfänger vergleichen.</span>
          {/if}
        </div>
      {/each}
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

  <div class="atts" data-testid="anhaenge">
    {#if attachNote}<p class="warning" role="status" data-testid="anhang-hinweis">{attachNote}</p>{/if}
    {#if attachments.length > 0}
      <ul aria-label="Anhänge">
        {#each attachments as a (a.id)}
          <li>
            <span>{a.name}</span> <small>{fmtSize(a.size)}</small>
            <button type="button" class="x" aria-label={`Anhang ${a.name} entfernen`} onclick={() => detach(a.id)}>
              <Icon name="close" size="s" />
            </button>
          </li>
        {/each}
      </ul>
      {#if attachTotal > MAX_ATTACH}
        <p class="error" role="alert">Die Anhänge sind zusammen größer als 20 MB und werden so nicht gesendet.</p>
      {/if}
    {/if}
  </div>

  <div class="dropbar">
    <button
      type="button"
      class="dropzone"
      class:active={dragging}
      onclick={attach}
      disabled={attaching || busy}
      aria-describedby="dropzone-hinweis"
      data-testid="datei-anhaengen"
    >
      <Icon name="clip" size="s" />
      <span>{attaching ? "Wird angehängt …" : dragging ? "Loslassen zum Anhängen" : "Dateien hierher ziehen oder klicken"}</span>
    </button>
    <small class="hint" id="dropzone-hinweis">Mehrere Dateien möglich, je höchstens 20 MB, zusammen höchstens 20 MB.</small>
  </div>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</form>

<style>
  .movenote {
    margin: 0;
  }
  .movenote:empty {
    position: absolute;
  }
  .chipmenu {
    position: fixed;
    z-index: 50;
    min-width: 180px;
    padding: var(--sp-1);
    display: grid;
    border-radius: var(--radius-m);
    background: var(--bg-content);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow-dialog);
  }
  .dragghost {
    position: fixed;
    z-index: 50;
    pointer-events: none;
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    max-width: 280px;
    padding: var(--sp-1) var(--sp-2);
    border-radius: var(--radius-s);
    background: var(--sel-bg);
    color: var(--on-accent);
    font-size: var(--fs-s);
    box-shadow: var(--shadow-s);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .menutitle {
    padding: var(--sp-1) var(--sp-2);
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .chipmenu button {
    justify-content: flex-start;
    border: 0;
    background: transparent;
    color: var(--text);
    text-align: left;
    font-weight: 400;
  }
  .chipmenu button:hover,
  .chipmenu button:focus-visible {
    background: var(--sel-bg);
    color: var(--on-accent);
    outline: none;
  }
  .compose {
    display: grid;
    gap: var(--sp-2);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }
  /* Variante B: Kopf mit Titel links, Aktionen und Senden rechts. */
  .headrow {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--sp-2) var(--sp-3);
  }
  .headactions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }
  .sendbtn {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    border-radius: var(--radius-pill);
    padding-inline: var(--sp-3);
  }
  /* Kompakte Kopfzeilen: An (Chips), Cc, Bcc, Betreff. */
  .fields {
    display: grid;
  }
  .fromrow {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 36px;
    padding: var(--sp-1) 0;
    border-bottom: 1px solid var(--line);
  }
  .fromrow label.inline {
    flex: none;
    min-width: 52px;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .fromrow select {
    flex: 1;
    min-width: 0;
    max-width: 100%;
  }
  .fromhint {
    margin: var(--sp-1) 0 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .subjectrow {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 36px;
    padding: var(--sp-1) 0;
    border-bottom: 1px solid var(--line);
  }
  .subjectrow:focus-within {
    border-bottom-color: var(--focus);
    box-shadow: 0 1px 0 var(--focus);
  }
  .subjectrow label.inline {
    flex: none;
    min-width: 52px;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .subjectrow input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    box-shadow: none;
    padding: 2px 0;
    outline: none;
    font-weight: 500;
  }
  .copies {
    all: unset;
    flex: none;
    padding: 2px var(--sp-2);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
    color: var(--text-2);
    cursor: pointer;
  }
  .copies:hover,
  .copies[aria-expanded="true"] {
    color: var(--text);
    background: var(--bg-hover);
  }
  .copies:focus-visible {
    outline: 2px solid var(--focus);
  }
  .dropbar {
    display: grid;
    gap: 2px;
  }
  .lockpill {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    padding: 2px var(--sp-2);
    border-radius: 999px;
    font-size: var(--fs-s);
    font-weight: 600;
    background: var(--warn-bg);
    color: var(--warn);
  }
  .lockpill.on {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .atts {
    display: grid;
    gap: var(--sp-2);
  }
  /* Ablagefläche für Anhänge: gestrichelter Rahmen, beim Ziehen Akzent. */
  .dropzone {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--sp-2);
    width: 100%;
    min-height: 34px;
    padding: var(--sp-1) var(--sp-3);
    border: 1.5px dashed var(--line-strong);
    border-radius: var(--radius-m);
    background: var(--bg-field);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-s);
    cursor: pointer;
    box-shadow: none;
  }
  .dropzone:hover:not(:disabled) {
    color: var(--text);
    border-color: var(--text-2);
  }
  .dropzone.active {
    border-color: var(--accent);
    color: var(--accent);
    background: var(--accent-soft);
  }
  .dropzone:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .atts .warning,
  .dropbar .hint {
    margin: 0;
  }
  .atts ul {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .atts li {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    padding: 2px 2px 2px var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
  }
  .atts small {
    color: var(--text-2);
  }
  .atts .x {
    all: unset;
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-s);
    color: var(--text-2);
    cursor: pointer;
  }
  .atts .x:focus-visible {
    outline: 2px solid var(--focus);
  }
  .fwd {
    display: grid;
    gap: var(--sp-1);
  }
  .fwd .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
  }
  .plainswitch {
    justify-self: start;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    color: var(--text);
  }
  textarea {
    font: inherit;
    padding: var(--sp-2) var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    resize: vertical;
  }
  button.link {
    all: unset;
    color: var(--link);
    cursor: pointer;
    font-size: var(--fs-s);
    justify-self: start;
  }
  .protection {
    display: grid;
    gap: var(--sp-1);
  }
  label.check {
    display: flex;
    gap: var(--sp-1);
    align-items: center;
  }
  .keys {
    list-style: none;
    margin: 0;
    padding: 0;
    font-size: var(--fs-s);
  }
  .keys li {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-4);
    padding: var(--sp-1) 0;
  }
  .keys li.bad strong {
    color: var(--danger);
  }
  .found {
    display: grid;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    padding: var(--sp-1) var(--sp-2);
    border-left: 3px solid var(--line-strong);
  }
  .small {
    padding: var(--sp-1) var(--sp-2);
    font-size: var(--fs-xs);
  }
  .saved {
    align-self: center;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .warning {
    margin: 0;
    padding: var(--sp-1) var(--sp-2);
    border-left: 3px solid var(--warn);
    background: var(--warn-bg);
    color: var(--text);
  }
  .fpr {
    font-family: ui-monospace, monospace;
    color: var(--text-2);
  }
</style>
