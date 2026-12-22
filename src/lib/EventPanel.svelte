<script lang="ts">
  // Terminbereich: Ansehen, Anlegen, Bearbeiten, Löschen. Lehnt der Server
  // eine Änderung ab (geändert in der Zwischenzeit), zeigt der Bereich beide
  // Fassungen, bis der Nutzer entscheidet.
  import * as api from "./api";
  import { addDays, fromInputs, isoDate, isoTime, whenLabel } from "./caldates";
  import { recipientChip, recipientParts } from "./format";
  import Icon from "./Icon.svelte";
  import LinkConfirm from "./LinkConfirm.svelte";
  import RecipientInput from "./RecipientInput.svelte";
  import { collectionColor } from "./davcolors";
  import { onDestroy, onMount, tick } from "svelte";

  let {
    itemId,
    occurrence = null,
    day,
    slot = null,
    calendars,
    onclose,
    onchanged,
    ondeleted,
    onnotice = () => {},
  }: {
    itemId: number | null;
    /** Angeklicktes Vorkommen eines wiederkehrenden Termins (Kalender). */
    occurrence?: api.EventOccurrence | null;
    day: Date | null;
    /** Neuer Termin: vorgegebener Zeitraum (Klick/Ziehen im Kalender). */
    slot?: { start: Date; end: Date } | null;
    calendars: api.DavCollection[];
    onclose: () => void;
    /** Nach Speichern/Löschen: neue ID oder null (gelöscht). */
    onchanged: (id: number | null) => void;
    /** Feature 46: Termin gelöscht (die Ansicht wählt das nächste Element);
     *  mit `start` nur dieses Vorkommen einer Serie (#159). Ohne Angabe wie
     *  `onchanged(null)` bzw. bei einem Vorkommen `onchanged(id)`. */
    ondeleted?: (id: number, start?: number) => void;
    /** Hinweis an die Ansicht (z. B. Löschen vorgemerkt). */
    onnotice?: (msg: string) => void;
  } = $props();

  let item = $state<Extract<api.ItemView, { kind: "event" }> | null>(null);
  let editing = $state(false);
  let busy = $state(false);
  let error = $state("");
  let info = $state("");
  let confirmDelete = $state(false);
  // #159: Löschen eines Serientermins: erst wählen, nur dieser Termin oder
  // die ganze Serie; die Wahl ist die Bestätigung.
  let askDelete = $state(false);
  let deleteBox = $state<HTMLDivElement | null>(null);

  // Formular
  let summary = $state("");
  let location = $state("");
  let description = $state("");
  let allDay = $state(false);
  let sDate = $state("");
  let sTime = $state("09:00");
  let eDate = $state("");
  let eTime = $state("10:00");
  let collectionId = $state<number | null>(null);
  // Erinnerung (Feature 38): Auswahl als Text; gesendet wird nur eine Änderung.
  let alarmSel = $state("default");
  let alarmStart = $state("default");
  let defaultAlarm = $state<number | null>(null);
  void Promise.resolve()
    .then(() => api.notifyPreferencesGet())
    .then((p) => (defaultAlarm = p?.defaultAlarm ?? null))
    .catch(() => {});
  const alarmKey = (a: api.AlarmChoice | undefined): string =>
    !a || a.kind === "default" ? "default" : a.kind === "before" ? String(a.minutes) : a.kind;
  const minutesLabel = (m: number) =>
    m >= 1440 ? `${m / 1440} ${m === 1440 ? "Tag" : "Tage"}` : m >= 60 ? `${m / 60} ${m === 60 ? "Stunde" : "Stunden"}` : `${m} Minuten`;
  function alarmChoice(k: string): api.AlarmChoice {
    if (k === "default") return { kind: "default" };
    if (k === "none") return { kind: "none" };
    if (k === "custom") return { kind: "custom" };
    return { kind: "before", minutes: Number(k) };
  }
  const alarmText = (a: api.AlarmChoice | undefined): string | null =>
    a?.kind === "before" ? `Erinnerung ${minutesLabel(a.minutes)} vorher` : a?.kind === "none" ? "Keine Erinnerung" : a?.kind === "custom" ? "Eigene Erinnerung" : null;

  // Links aus der Notiz (Bug 30): Ziel anzeigen, Öffnen nach Bestätigung.
  let confirmLink = $state<number | null>(null);
  // #190: Während der Bestätigung bleibt die Oberkante des Dialogs stehen.
  // Sonst würde der zentrierte Dialog beim Wachsen nach oben rücken und der
  // Bestätigen-Knopf unter dem Mauszeiger wegwandern.
  let pinnedTop = $state(0);
  const pinned = $derived(confirmLink !== null && pinnedTop > 0);
  function askLink(n: number) {
    // Nicht gerundet (`offsetTop` rundet auf ganze Pixel).
    pinnedTop = dialog?.getBoundingClientRect().top ?? 0;
    confirmLink = n;
  }
  async function openLink(n: number) {
    if (!item) return;
    error = "";
    try {
      await api.davOpenLink(item.id, n);
    } catch (e) {
      error = api.errorText(e);
    } finally {
      confirmLink = null;
    }
  }

  // Teilnehmer (Adresszeile wie im Verfassen) und Konto für Einladungen.
  let attendeesText = $state("");
  let accounts = $state<api.Account[]>([]);
  let orgAccount = $state<string | null>(null);
  void Promise.resolve()
    .then(() => api.listAccounts())
    .then((a) => (accounts = a ?? []))
    .catch(() => {});
  const ownEmails = $derived(accounts.map((a) => a.email.toLowerCase()));
  // Adressen aus den Chips und dem angefangenen Eintrag; geprüft wird im Kern.
  const attendeeList = $derived.by(() => {
    const p = recipientParts(attendeesText);
    return [...p.done, p.rest]
      .map((e) => recipientChip(e).address.toLowerCase())
      .filter((a) => a.length > 0);
  });
  /** Teilnehmer ändert nur der Organisator (eigene Adresse) bzw. bei
   *  Terminen ohne Organisator jeder. */
  const canInvite = $derived(!item?.server?.organizer || ownEmails.includes(item.server.organizer.email));
  const removedAttendees = $derived(
    (item?.server?.attendees ?? []).filter((a) => !attendeeList.includes(a.email)).length,
  );
  const STATUS: Record<string, string> = { accepted: "Zugesagt", tentative: "Vielleicht", declined: "Abgesagt" };
  const statusLabel = (st: string) => STATUS[st] ?? "Offen";
  const ownInvite = $derived(
    !!item?.server?.organizer && (item.server.attendees?.length ?? 0) > 0 && ownEmails.includes(item.server.organizer.email),
  );

  // Serien (Feature 36): immer bearbeitbar (Vorgabe Andreas 2026-12-07, #134).
  let scope = $state<"series" | "occurrence">("series");
  let askScope = $state(false);
  let scopeBox = $state<HTMLDivElement | null>(null);
  let repFreq = $state<api.RecurrenceFreq | "" | "custom">("");
  let repInitFreq = $state<api.RecurrenceFreq | "" | "custom">("");
  let repInterval = $state<number | null>(1);
  let repEnd = $state<"never" | "until" | "count">("never");
  let repUntil = $state("");
  let repCount = $state<number | null>(10);
  let repStart = $state("");
  const recurringItem = $derived(!!item?.server?.recurring);
  const occEditable = $derived(!!occurrence && !occurrence.partial && occurrence.itemId === item?.id);
  const repUnit = $derived(api.RECURRENCE_FREQS.find((f) => f.id === repFreq)?.unit[1] ?? "");
  const repKey = () => JSON.stringify([repFreq, repInterval, repEnd, repUntil, repCount]);

  function fillRepeat(info: api.RecurrenceInfo | null | undefined) {
    const r = info?.rule ?? null;
    repFreq = info && !r ? "custom" : (r?.freq ?? "");
    repInitFreq = repFreq;
    repInterval = r?.interval ?? 1;
    repEnd = r?.end.kind ?? "never";
    repUntil = r?.end.kind === "until" ? r.end.date : "";
    repCount = r?.end.kind === "count" ? r.end.count : 10;
    repStart = repKey();
  }

  /** Wiederholung als Text, z. B. „alle 2 Wochen, 3 Termine“. */
  function repeatLabel(r: api.Recurrence): string {
    const f = api.RECURRENCE_FREQS.find((x) => x.id === r.freq);
    let t = r.interval > 1 ? `alle ${r.interval} ${f?.unit[1] ?? ""}` : (f?.label.toLowerCase() ?? "");
    if (r.end.kind === "until") {
      const [y, m, d] = r.end.date.split("-");
      t += `, bis ${d}.${m}.${y}`;
    } else if (r.end.kind === "count") t += `, ${r.end.count} Termine`;
    return t;
  }

  /** Geänderte Wiederholung; `undefined` = unverändert, `null` = ungültig. */
  function recurrenceChange(): api.RecurrenceChange | undefined | null {
    if (scope === "occurrence" || repKey() === repStart || repFreq === "custom") return undefined;
    if (repFreq === "") return recurringItem ? { kind: "none" } : undefined;
    const interval = Math.trunc(Number(repInterval));
    if (!(interval >= 1 && interval <= 99)) {
      error = "Wiederholung: Intervall 1 bis 99.";
      return null;
    }
    let end: api.RecurrenceEnd = { kind: "never" };
    if (repEnd === "until") {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(repUntil) || repUntil < sDate) {
        error = "Das Ende der Wiederholung liegt vor dem Beginn.";
        return null;
      }
      end = { kind: "until", date: repUntil };
    } else if (repEnd === "count") {
      const c = Math.trunc(Number(repCount));
      if (!(c >= 1 && c <= 999)) {
        error = "Wiederholung: 1 bis 999 Termine.";
        return null;
      }
      end = { kind: "count", count: c };
    }
    return { kind: "set", rule: { freq: repFreq, interval, end } };
  }

  // Abonnierte Kalender sind nur lesbar: nie Ziel für neue Termine.
  const writable = $derived(calendars.filter((c) => c.enabled && !c.readonly));
  const calendar = $derived(item ? calendars.find((c) => c.id === item!.collectionId) : undefined);

  function fill(v: api.EventView | null) {
    summary = v?.summary ?? "";
    location = v?.location ?? "";
    description = v?.description ?? "";
    allDay = v?.allDay ?? false;
    attendeesText = (v?.attendees ?? []).map((a) => a.email).join(", ");
    alarmSel = alarmStart = alarmKey(v?.alarm);
    if (v?.allDay && v.startDate) {
      sDate = v.startDate;
      eDate = v.endDate ? isoDate(addDays(new Date(`${v.endDate}T00:00`), -1)) : v.startDate;
    } else if (v) {
      const s = new Date(v.start * 1000);
      const e = new Date(v.end * 1000);
      sDate = isoDate(s);
      sTime = isoTime(s);
      eDate = isoDate(e);
      eTime = isoTime(e);
    }
  }

  async function load(id: number) {
    error = "";
    try {
      const v = await api.davItem(id);
      if (v.kind === "event") item = v;
    } catch (e) {
      error = api.errorText(e);
    }
  }

  $effect(() => {
    confirmDelete = false;
    askScope = false;
    askDelete = false;
    scope = "series";
    if (itemId !== null) {
      editing = false;
      item = null;
      void load(itemId);
    } else {
      item = null;
      editing = true;
      fill(null);
      if (slot) {
        sDate = isoDate(slot.start);
        sTime = isoTime(slot.start);
        eDate = isoDate(slot.end);
        eTime = isoTime(slot.end);
      } else {
        const d = day ?? new Date();
        sDate = eDate = isoDate(d);
        sTime = "09:00";
        eTime = "10:00";
      }
      collectionId = writable[0]?.id ?? null;
      orgAccount = null;
      fillRepeat(null);
    }
  });

  // Vorgabe für das Konto der Einladungen: dem Kalender zugeordnetes
  // Konto (Einstellungen), sonst das erste.
  $effect(() => {
    if (item || orgAccount !== null || accounts.length === 0) return;
    const coll = collectionId;
    const list = accounts;
    void Promise.all(list.map((a) => Promise.resolve().then(() => api.inviteCalendarGet(a.id)).catch(() => null))).then((ids) => {
      if (orgAccount !== null) return;
      orgAccount = list[ids.findIndex((id) => id !== null && id === coll)]?.id ?? list[0]?.id ?? null;
    });
  });

  function startEdit() {
    if (!item?.server || item.mine) return;
    askDelete = false;
    if (item.server.recurring) {
      askScope = true;
      void tick().then(() => scopeBox?.querySelector<HTMLButtonElement>("button")?.focus());
      return;
    }
    scope = "series";
    fill(item.server);
    fillRepeat(null);
    editing = true;
  }

  /** Nach der Frage „nur dieser Termin“ oder „ganze Serie“. */
  function chooseScope(s: "series" | "occurrence") {
    const v = item?.server;
    if (!v) return;
    askScope = false;
    scope = s === "occurrence" && occEditable ? "occurrence" : "series";
    fill(v);
    fillRepeat(v.recurrence);
    if (scope === "occurrence" && occurrence) {
      summary = occurrence.title;
      location = occurrence.location;
      const st = new Date(occurrence.start * 1000);
      const en = new Date(occurrence.end * 1000);
      sDate = isoDate(st);
      if (v.allDay) {
        eDate = isoDate(occurrence.end > occurrence.start ? addDays(en, -1) : st);
      } else {
        sTime = isoTime(st);
        eDate = isoDate(en);
        eTime = isoTime(en);
      }
    }
    editing = true;
  }

  function cancelScope() {
    askScope = false;
    void tick().then(() => document.querySelector<HTMLElement>('[data-testid="termin-bearbeiten"]')?.focus());
  }

  function escScope(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      cancelScope();
    }
  }

  function cancelEdit() {
    if (!item) return onclose();
    editing = false;
    scope = "series";
  }

  const occLabel = $derived(
    occurrence ? new Date(occurrence.start * 1000).toLocaleDateString("de-DE", { weekday: "short", day: "numeric", month: "long" }) : "",
  );

  function input(): api.EventInput | null {
    if (!summary.trim()) {
      error = "Bitte einen Titel eingeben.";
      return null;
    }
    if (allDay) {
      if (!sDate || !eDate || eDate < sDate) {
        error = "Das Ende liegt vor dem Beginn.";
        return null;
      }
      return { summary, location, description, allDay, start: 0, end: 0, startDate: sDate, endDate: eDate, ...invites() };
    }
    const start = fromInputs(sDate, sTime);
    const end = fromInputs(eDate, eTime);
    if (!Number.isFinite(start) || !Number.isFinite(end)) {
      error = "Datum oder Uhrzeit ist ungültig.";
      return null;
    }
    if (end < start) {
      error = "Das Ende liegt vor dem Beginn.";
      return null;
    }
    return { summary, location, description, allDay, start, end, startDate: null, endDate: null, ...invites() };
  }

  /** Teilnehmer nur mitschicken, wenn sie geändert werden dürfen. */
  function invites(): Pick<api.EventInput, "attendees" | "organizerAccount" | "alarm"> {
    // Teilnehmer und Erinnerung gelten für die ganze Serie.
    if (scope === "occurrence") return {};
    const alarm = alarmSel !== alarmStart ? { alarm: alarmChoice(alarmSel) } : {};
    if (!canInvite) return alarm;
    return { attendees: attendeeList, organizerAccount: item ? null : orgAccount, ...alarm };
  }

  async function save() {
    error = "";
    info = "";
    const ev = input();
    if (!ev) return;
    const rec = recurrenceChange();
    if (rec === null) return;
    if (item && recurringItem) {
      ev.scope = scope === "occurrence" && occurrence ? { kind: "occurrence", start: occurrence.start } : { kind: "series" };
    }
    if (rec) ev.recurrence = rec;
    if (ev.scope || ev.recurrence) ev.tz = api.localZone();
    const coll = item?.collectionId ?? collectionId;
    if (coll === null) {
      error = "Kein beschreibbarer Kalender vorhanden (abonnierte Kalender sind nur lesbar).";
      return;
    }
    busy = true;
    try {
      const mailing = (ev.attendees?.length ?? 0) > 0 || removedAttendees > 0 || (scope === "occurrence" && ownInvite);
      const r = await api.davSaveEvent(coll, item?.id ?? null, ev);
      editing = false;
      scope = "series";
      onchanged(r.id);
      await load(r.id);
      info = api.outcomeText(r.outcome) + (mailing ? " Einladungen und Absagen liegen im Postausgang." : "");
    } catch (e) {
      error = api.errorText(e);
      // Bei einem Konflikt liegen jetzt beide Fassungen vor.
      if (item) {
        await load(item.id);
        if (item?.mine) editing = false;
      }
    } finally {
      busy = false;
    }
  }

  async function remove() {
    if (!item) return;
    if (item.server?.recurring) {
      if (askDelete) return;
      askScope = false;
      confirmDelete = false;
      askDelete = true;
      void tick().then(() => deleteBox?.querySelector<HTMLButtonElement>("button")?.focus());
      return;
    }
    if (!confirmDelete) {
      confirmDelete = true;
      return;
    }
    await removeAll();
  }

  /** Nur dieses Vorkommen löschen (EXDATE im Kern). */
  async function removeOccurrence() {
    if (!item || !occurrence || !occEditable) return;
    askDelete = false;
    busy = true;
    error = "";
    try {
      const id = item.id;
      const start = occurrence.start;
      const o = await api.davDeleteOccurrence(id, start, api.localZone());
      if (ondeleted) ondeleted(id, start);
      else {
        onchanged(id);
        await load(id);
      }
      if (o === "queued") onnotice("Server nicht erreichbar: Das Löschen ist vorgemerkt und wird automatisch gesendet.");
    } catch (e) {
      // load() leert die Meldung; daher danach setzen.
      const msg = api.errorText(e);
      await load(item.id);
      error = msg;
    } finally {
      busy = false;
    }
  }

  function cancelDelete() {
    askDelete = false;
    void tick().then(() => document.querySelector<HTMLElement>('[data-testid="termin-loeschen"]')?.focus());
  }

  function escDelete(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      cancelDelete();
    }
  }

  async function removeAll() {
    if (!item) return;
    askDelete = false;
    busy = true;
    error = "";
    try {
      const id = item.id;
      const o = await api.davDeleteItem(id);
      if (ondeleted) ondeleted(id);
      else onchanged(null);
      if (o === "queued") onnotice("Server nicht erreichbar: Das Löschen ist vorgemerkt und wird automatisch gesendet.");
    } catch (e) {
      // load() leert die Meldung; daher danach setzen.
      const msg = api.errorText(e);
      await load(item.id);
      error = msg;
    } finally {
      busy = false;
      confirmDelete = false;
    }
  }

  /** Entf-Taste im Kalender: wie der Papierkorb-Knopf (erst nachfragen,
   *  dann löschen); nicht bei Abo-Kalendern und während der Bearbeitung. */
  // #173: Termin als Dialog über dem Kalender (wie die Einstellungen).
  // Fokus beim Öffnen in den Dialog, beim Schließen zurück zum Auslöser.
  let dialog = $state<HTMLDivElement | null>(null);
  let opener: HTMLElement | null = null;
  onMount(() => {
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialog?.focus();
  });
  onDestroy(() => {
    if (opener?.isConnected && (document.activeElement === document.body || !document.activeElement)) opener.focus();
  });

  function dialogKey(e: KeyboardEvent) {
    if (e.key !== "Escape" || e.defaultPrevented) return;
    e.preventDefault();
    if (editing) cancelEdit();
    else onclose();
  }

  // Klick neben den Dialog schließt ihn (nicht beim Bearbeiten: Eingaben
  // gingen verloren). Nur wenn Drücken und Loslassen daneben waren.
  let downOutside = false;
  function backdropDown(e: PointerEvent) {
    downOutside = e.target === e.currentTarget;
  }
  function backdropClick(e: MouseEvent) {
    if (downOutside && e.target === e.currentTarget && !editing && !busy) onclose();
    downOutside = false;
  }

  // #173: Notiz immer als HTML – vom Kern bereinigt, über `smc-html` in einem
  // <iframe sandbox> ohne Freigaben (wie Mails). Scheitert das, bleibt der
  // reine Text.
  let descUrl = $state<string | null>(null);
  let descFailed = $state(false);
  let descSeq = 0;
  $effect(() => {
    const it = item;
    const v = it?.server;
    const seq = ++descSeq;
    descUrl = null;
    descFailed = false;
    if (!it || !v || !(v.description || v.htmlDescription)) return;
    api.davEventHtml(it.id).then(
      (h) => {
        if (seq !== descSeq) return;
        if (h.url) descUrl = h.url;
        else descFailed = true;
      },
      () => {
        if (seq === descSeq) descFailed = true;
      },
    );
  });

  export function requestDelete() {
    if (!item || editing || busy || calendar?.readonly) return;
    void remove();
  }

  async function discard() {
    if (!item) return;
    busy = true;
    error = "";
    info = "";
    try {
      const id = item.id;
      await api.davDiscardPending(id);
      if (item.pending === "create") onchanged(null);
      else {
        onchanged(id);
        await load(id);
      }
    } catch (e) {
      error = api.errorText(e);
    } finally {
      busy = false;
    }
  }

  async function resolve(keepMine: boolean) {
    if (!item) return;
    busy = true;
    error = "";
    try {
      const id = item.id;
      const o = await api.davResolveConflict(id, keepMine);
      onchanged(id);
      await load(id);
      info = api.outcomeText(o);
    } catch (e) {
      // load() leert die Meldung; daher danach setzen.
      const msg = api.errorText(e);
      await load(item.id);
      error = msg;
    } finally {
      busy = false;
    }
  }
</script>

<div class="overlay" role="presentation" onkeydown={dialogKey} onpointerdown={backdropDown} onclick={backdropClick}>
<div class="panel" role="dialog" aria-modal="true" aria-label="Termin" tabindex="-1" bind:this={dialog} class:pinned style:--pin="{pinnedTop}px" data-testid="termin-dialog">
  <div class="toolbar" role="toolbar" aria-label="Termin">
    {#if item && !editing && !calendar?.readonly}
      <button
        type="button"
        class="iconbtn"
        aria-label="Bearbeiten"
        title="Bearbeiten"
        aria-disabled={item.mine ? "true" : undefined}
        aria-expanded={item.server?.recurring ? askScope : undefined}
        onclick={startEdit}
        data-testid="termin-bearbeiten"
      >
        <Icon name="edit" />
      </button>
      <button
        type="button"
        class="iconbtn"
        class:danger={confirmDelete || askDelete}
        disabled={busy}
        aria-expanded={item.server?.recurring ? askDelete : undefined}
        onclick={remove}
        title="Löschen"
        data-testid="termin-loeschen"
      >
        <Icon name="trash" />
        <span class="sr-only">{confirmDelete ? "Löschen bestätigen" : "Löschen …"}</span>
      </button>
    {/if}
    <span class="grow"></span>
    <button type="button" class="iconbtn" aria-label="Schließen" title="Schließen (Esc)" onclick={onclose}><Icon name="close" /></button>
  </div>

  <div class="body">
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if info}<p class="info" role="status">{info}</p>{/if}
    {#if item && calendar?.readonly}
      <p class="pill" data-testid="abo-hinweis">Abonnierter Kalender – nur lesbar</p>
    {/if}
    {#if item?.pending && !editing}
      <div class="queued" role="status">
        <p class="pill"><Icon name="sync" size="s" /> {item.pending === "delete" ? "Löschen" : "Änderung"} wartet auf den Server</p>
        {#if item.pendingError}<p class="hint">Letzter Versuch: {item.pendingError}</p>{/if}
        <button type="button" class="link" disabled={busy} onclick={discard} data-testid="verwerfen">Lokale Änderung verwerfen</button>
      </div>
    {/if}
    {#if confirmDelete}
      <p class="warning" role="status">
        Termin wirklich löschen? Er wird auch auf dem Server gelöscht.{ownInvite ? " Alle Teilnehmer erhalten eine Absage per E-Mail." : ""} Erneut auf den Papierkorb klicken.
      </p>
    {/if}

    {#if askDelete && !editing}
      <div class="scope" role="group" aria-labelledby="serie-loeschen-frage" bind:this={deleteBox} data-testid="serie-loeschen-frage">
        <p id="serie-loeschen-frage" class="v-title">Wiederkehrenden Termin löschen</p>
        <div class="actions">
          {#if occEditable}
            <button type="button" class="danger" onclick={removeOccurrence} onkeydown={escDelete} data-testid="nur-diesen-loeschen">Nur diesen Termin löschen ({occLabel})</button>
          {/if}
          <button type="button" class="danger" class:secondary={occEditable} onclick={removeAll} onkeydown={escDelete} data-testid="serie-loeschen">Ganze Serie löschen</button>
          <button type="button" class="secondary" onclick={cancelDelete} onkeydown={escDelete}>Abbrechen</button>
        </div>
        <p class="hint">
          {#if occurrence?.partial}Diese Wiederholung lässt sich nur mit der ganzen Serie löschen.{:else if !occEditable}Einen einzelnen Termin wählst du im Kalender aus.{:else}Nur dieser Termin entfällt; die übrigen Termine der Serie bleiben.{/if}
          {ownInvite ? " Alle Teilnehmer erhalten die Änderung per E-Mail (bei der ganzen Serie eine Absage)." : ""}
        </p>
      </div>
    {/if}

    {#if askScope && !editing}
      <div
        class="scope"
        role="group"
        aria-labelledby="serie-frage"
        bind:this={scopeBox}
        data-testid="serie-frage"
      >
        <p id="serie-frage" class="v-title">Wiederkehrenden Termin bearbeiten</p>
        <div class="actions">
          {#if occEditable}
            <button type="button" onclick={() => chooseScope("occurrence")} onkeydown={escScope} data-testid="nur-dieser">Nur diesen Termin ({occLabel})</button>
          {/if}
          <button type="button" class:secondary={occEditable} onclick={() => chooseScope("series")} onkeydown={escScope} data-testid="ganze-serie">Ganze Serie</button>
          <button type="button" class="secondary" onclick={cancelScope} onkeydown={escScope}>Abbrechen</button>
        </div>
        {#if occurrence?.partial}
          <p class="hint">Diese Wiederholung lässt sich nur als ganze Serie bearbeiten.</p>
        {:else if !occEditable}
          <p class="hint">Einen einzelnen Termin wählst du im Kalender aus.</p>
        {/if}
      </div>
    {/if}

    {#if editing}
      <form onsubmit={(e) => { e.preventDefault(); void save(); }}>
        <h2>{item ? (scope === "occurrence" ? `Nur diesen Termin bearbeiten (${occLabel})` : recurringItem ? "Serie bearbeiten" : "Termin bearbeiten") : "Neuer Termin"}</h2>
        <label>Titel <input bind:value={summary} maxlength="300" required data-testid="titel" /></label>
        <label class="check"><input type="checkbox" bind:checked={allDay} disabled={recurringItem} aria-describedby={recurringItem ? "ganztags-hinweis" : undefined} /> Ganztägig</label>
        {#if recurringItem}<p class="hint" id="ganztags-hinweis">Bei Serien lässt sich „ganztägig“ nicht umstellen.</p>{/if}
        <div class="row">
          <label>Beginn <input type="date" bind:value={sDate} required data-testid="beginn-datum" /></label>
          {#if !allDay}<label>Uhrzeit <input type="time" bind:value={sTime} required data-testid="beginn-zeit" /></label>{/if}
        </div>
        <div class="row">
          <label>Ende <input type="date" bind:value={eDate} required data-testid="ende-datum" /></label>
          {#if !allDay}<label>Uhrzeit <input type="time" bind:value={eTime} required data-testid="ende-zeit" /></label>{/if}
        </div>
        <label>Ort <input bind:value={location} maxlength="300" /></label>
        <label>Notiz <textarea bind:value={description} rows="5" maxlength="10000"></textarea></label>
        {#if item?.server?.htmlDescription}
          <p class="hint" data-testid="notiz-html-hinweis">Die Notiz liegt auch formatiert vor. Änderst du sie, gilt danach nur noch dieser Text.</p>
        {/if}
        {#if scope !== "occurrence"}
          <label>Erinnerung
            <select bind:value={alarmSel} data-testid="erinnerung">
              <option value="default">Standard ({defaultAlarm === null ? "keine" : `${minutesLabel(defaultAlarm)} vorher`})</option>
              <option value="none">Keine</option>
              {#each api.ALARM_MINUTES as m (m)}<option value={String(m)}>{minutesLabel(m)} vorher</option>{/each}
              {#if alarmStart === "custom"}<option value="custom">Wie bisher (eigene Erinnerung)</option>{/if}
            </select>
          </label>
        {/if}
        {#if scope !== "occurrence"}
          <fieldset class="repeat" data-testid="wiederholung">
            <legend>Wiederholung</legend>
            <label>Wiederholen
              <select bind:value={repFreq} data-testid="wiederholung-art">
                <option value="">Nie (einmalig)</option>
                {#if repInitFreq === "custom"}<option value="custom">Eigene Wiederholung (unverändert)</option>{/if}
                {#each api.RECURRENCE_FREQS as f (f.id)}<option value={f.id}>{f.label}</option>{/each}
              </select>
            </label>
            {#if repFreq && repFreq !== "custom"}
              <div class="row">
                <label>Alle ({repUnit})
                  <input type="number" min="1" max="99" step="1" bind:value={repInterval} data-testid="wiederholung-intervall" />
                </label>
                <label>Ende
                  <select bind:value={repEnd} data-testid="wiederholung-ende">
                    <option value="never">Nie</option>
                    <option value="until">Am Datum</option>
                    <option value="count">Nach Anzahl</option>
                  </select>
                </label>
              </div>
              {#if repEnd === "until"}
                <label>Letzter Tag <input type="date" bind:value={repUntil} min={sDate} data-testid="wiederholung-bis" /></label>
              {:else if repEnd === "count"}
                <label>Anzahl Termine <input type="number" min="1" max="999" step="1" bind:value={repCount} data-testid="wiederholung-anzahl" /></label>
              {/if}
            {/if}
            {#if recurringItem && repFreq === "" && item?.server?.recurrence?.exceptions}
              <p class="hint" data-testid="ausnahmen-hinweis">Ohne Wiederholung entfallen geänderte und abgesagte Einzeltermine.</p>
            {/if}
            {#if recurringItem && repFreq !== "" && repFreq !== repInitFreq && item?.server?.recurrence?.exceptions}
              <p class="hint">Geänderte und abgesagte Einzeltermine bleiben an ihrem bisherigen Datum.</p>
            {/if}
          </fieldset>
        {/if}
        {#if scope === "occurrence"}
          <p class="hint" data-testid="nur-dieser-hinweis">Änderungen gelten nur für diesen Termin; Teilnehmer, Erinnerung und Wiederholung gelten für die ganze Serie.</p>
        {:else if canInvite}
          <div class="invitees" data-testid="teilnehmer-feld">
            <RecipientInput label="Teilnehmer" bind:value={attendeesText} placeholder="name@example.org" testid="teilnehmer" chips />
            {#if attendeeList.length > 0 || removedAttendees > 0}
              <p class="hint" data-testid="einladung-hinweis">
                Beim Speichern erhält jeder Teilnehmer eine Einladung per E-Mail{item ? " (alle bei Änderungen an Zeit, Titel, Ort oder Notiz, sonst nur neue)" : ""}.{removedAttendees > 0 ? " Entfernte Teilnehmer erhalten eine Absage." : ""}
              </p>
            {/if}
            {#if !item && attendeeList.length > 0 && accounts.length > 1}
              <label>Einladen als
                <select bind:value={orgAccount} data-testid="einladen-als">
                  {#each accounts as a (a.id)}<option value={a.id}>{a.name} &lt;{a.email}&gt;</option>{/each}
                </select>
              </label>
            {/if}
          </div>
        {:else}
          <p class="hint">Teilnehmer ändert nur der Organisator.</p>
        {/if}
        {#if !item}
          <label>Kalender
            <select bind:value={collectionId} data-testid="kalender-wahl">
              <!-- Nur beschreibbare Kalender (keine Abos) -->
              {#each writable as c (c.id)}<option value={c.id}>{c.name}</option>{/each}
            </select>
          </label>
        {/if}
        <div class="actions">
          <button type="submit" disabled={busy}>{busy ? "Wird gespeichert …" : "Speichern"}</button>
          <button type="button" class="secondary" onclick={cancelEdit}>Abbrechen</button>
        </div>
        <p class="hint">Wird direkt auf dem Server gespeichert.</p>
      </form>
    {:else if item}
      {#if item.mine}
        <div class="conflict" role="alert">
          <p class="pill warn"><Icon name="warning" size="s" /> Konflikt: Der Termin wurde inzwischen auf dem Server geändert.</p>
          <div class="versions">
            <section>
              <h3>Auf dem Server</h3>
              {#if item.server}
                <p class="v-title">{item.server.summary || "(ohne Titel)"}</p>
                <p class="v-meta">{whenLabel(item.server)}</p>
                {#if item.server.location}<p class="v-meta">{item.server.location}</p>{/if}
              {:else}
                <p class="hint">Auf dem Server gelöscht.</p>
              {/if}
            </section>
            <section>
              <h3>Deine Änderung</h3>
              <p class="v-title">{item.mine.summary || "(ohne Titel)"}</p>
              <p class="v-meta">{whenLabel(item.mine)}</p>
              {#if item.mine.location}<p class="v-meta">{item.mine.location}</p>{/if}
            </section>
          </div>
          <div class="actions">
            <button type="button" disabled={busy} onclick={() => resolve(true)} data-testid="meine-fassung">Meine Fassung übernehmen</button>
            <button type="button" class="secondary" disabled={busy} onclick={() => resolve(false)} data-testid="server-fassung">Serverfassung behalten</button>
          </div>
        </div>
      {/if}
      {#if item.server}
        {@const v = item.server}
        <p class="cal"><span class="swatch" style:--cal-color={collectionColor(calendar)}></span>{calendar?.name ?? ""}</p>
        <h1>{v.summary || "(ohne Titel)"}</h1>
        <p class="when">{whenLabel(v)}</p>
        {#if v.recurring}
          <p class="pill" data-testid="serie-hinweis">
            <Icon name="sync" size="s" /> Wiederkehrend{v.recurrence?.rule ? ` – ${repeatLabel(v.recurrence.rule)}` : ""}
          </p>
        {/if}
        {#if v.location}<p class="line"><Icon name="pin" size="s" /> {v.location}</p>{/if}
        {#if alarmText(v.alarm)}<p class="line" data-testid="termin-erinnerung"><Icon name="bell" size="s" /> {alarmText(v.alarm)}</p>{/if}
        {#if (v.attendees?.length ?? 0) > 0}
          <section class="people" aria-label="Teilnehmer" data-testid="teilnehmer-liste">
            <h3>Teilnehmer</h3>
            {#if v.organizer}<p class="hint">Organisator: {v.organizer.name || v.organizer.email}</p>{/if}
            <ul>
              {#each v.attendees ?? [] as a (a.email)}
                <li>
                  <span class="who" title={a.email}>{a.name || a.email}</span>
                  <span class="st st-{STATUS[a.status] ? a.status : 'open'}" data-testid="teilnehmer-status">{statusLabel(a.status)}</span>
                  {#if a.via}
                    <small class="hint">{a.via === "signed" ? "signierte Antwort" : "Antwort nicht signiert"}</small>
                  {/if}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if (v.links ?? []).some((l) => l)}
          <section class="links" aria-labelledby="termin-links-titel" data-testid="termin-links">
            <h3 id="termin-links-titel">Links in diesem Termin</h3>
            <ol>
              {#each v.links ?? [] as href, i (i)}
                {#if href}
                  <li>
                    <span class="num">[{i + 1}]</span>
                    <span class="target" title={href} data-testid="termin-link-ziel">{href}</span>
                    <LinkConfirm
                      {href}
                      pending={confirmLink === i + 1}
                      onask={() => askLink(i + 1)}
                      onconfirm={() => void openLink(i + 1)}
                      oncancel={() => (confirmLink = null)}
                      askTestid="termin-link-oeffnen"
                      confirmTestid="termin-link-ja"
                    />
                  </li>
                {/if}
              {/each}
            </ol>
          </section>
        {/if}
        {#if descUrl}
          <iframe
            class="descframe"
            src={descUrl}
            sandbox=""
            referrerpolicy="no-referrer"
            title="Notiz des Termins (abgeschottet)"
            data-testid="termin-notiz-html"
          ></iframe>
        {:else if descFailed && v.description}
          <pre class="desc" data-testid="termin-notiz-text">{v.description}</pre>
        {/if}
      {:else}
        <p class="hint">Dieser Eintrag kann nicht gelesen werden.</p>
      {/if}
    {:else}
      <p class="hint">Wird geladen …</p>
    {/if}
  </div>
</div>
</div>

<style>
  .scope {
    display: grid;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-m);
  }
  .scope .hint {
    margin: 0;
  }
  .repeat {
    display: grid;
    gap: var(--sp-2);
    margin: 0;
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
  }
  .repeat legend {
    padding: 0 var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .repeat .hint {
    margin: 0;
  }
  .links h3 {
    font-size: var(--fs-base);
    margin: var(--sp-3) 0 var(--sp-2);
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
    min-width: 0;
    font-size: var(--fs-s);
  }
  .links .num {
    color: var(--text-2);
  }
  /* #173: lange Ziele einzeilig gekürzt (voll im Tooltip und in der
   * Bestätigung), nie waagrecht scrollen. */
  .links .target {
    color: var(--text-2);
    flex: 1 1 0;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .invitees {
    display: grid;
    gap: var(--sp-1);
  }
  .people h3 {
    margin: var(--sp-3) 0 var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-2);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .people ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--sp-1);
  }
  .people li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-2);
  }
  .people .who {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .st {
    padding: 0 var(--sp-2);
    border-radius: var(--radius-pill);
    font-size: var(--fs-xs);
    font-weight: 600;
    background: var(--bg-subtle);
    color: var(--text-2);
  }
  .st-accepted {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .st-tentative {
    background: var(--warn-bg);
    color: var(--warn);
  }
  .st-declined {
    background: var(--danger-bg);
    color: var(--danger);
  }
  /* #173: Dialog über dem Kalender wie die Einstellungen. Nie höher als das
   * Fenster; nur der Inhalt scrollt, und nur senkrecht. */
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 20;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--sp-4);
  }
  .panel {
    width: min(640px, 100%);
    max-height: min(760px, 100%);
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-content);
    border-radius: var(--radius-l);
    box-shadow: var(--shadow-dialog);
    overflow: hidden;
  }
  .panel:focus {
    outline: none;
  }
  .panel.pinned {
    align-self: flex-start;
    margin-top: calc(var(--pin) - var(--sp-4));
    max-height: min(760px, calc(100% - var(--pin) + var(--sp-4)));
  }
  .toolbar {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    padding: 0 var(--sp-3);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  .descframe {
    display: block;
    width: 100%;
    height: clamp(180px, 45vh, 420px);
    border: 1px solid var(--line);
    border-radius: var(--radius-m);
  }
  .grow {
    flex: 1;
  }
  .iconbtn.danger {
    color: var(--danger);
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    overflow-wrap: anywhere;
    padding: var(--sp-4);
    display: grid;
    align-content: start;
    gap: var(--sp-3);
  }
  form {
    display: grid;
    gap: var(--sp-3);
  }
  h1 {
    margin: 0;
    font-size: var(--fs-title);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-l);
  }
  h3 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--text-2);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
  }
  .actions {
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .cal {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--cal-color);
  }
  .when {
    margin: 0;
    color: var(--text);
  }
  .line {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
  }
  .desc {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: inherit;
    line-height: var(--lh);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    justify-self: start;
    margin: 0;
    padding: 3px 10px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    font-size: var(--fs-s);
  }
  .pill.warn {
    background: var(--warn-bg);
    color: var(--warn);
  }
  .queued {
    display: grid;
    gap: var(--sp-1);
    justify-items: start;
  }
  .queued .hint {
    margin: 0;
  }
  .conflict {
    display: grid;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-m);
  }
  .versions {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-3);
  }
  .v-title {
    margin: 0;
    font-weight: 600;
  }
  .v-meta {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-2);
  }
</style>
