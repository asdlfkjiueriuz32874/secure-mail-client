<script lang="ts">
  // Kalender: Seitenleiste (Kalender je DAV-Konto) | Monats- oder
  // Wochenansicht | Terminbereich (Ansehen, Bearbeiten, Konflikt).
  // Termine kommen aus dem Tresor; Zeiten in Ortszeit des Systems.
  import { layoutDay } from "./dayLayout";
  import { isWorkDay, loadWorkHours, offRanges, workHours } from "./workHours.svelte";
  import { onMount, tick, untrack } from "svelte";
  import * as api from "./api";
  import {
    WEEKDAYS,
    addDays,
    atMinutes,
    epoch,
    isoDate,
    monthGrid,
    onDay,
    rangeTitle,
    sameDay,
    slotMinutes,
    startOfDay,
    startOfWeek,
    timeLabel,
  } from "./caldates";
  import DavSidebar from "./DavSidebar.svelte";
  import EventPanel from "./EventPanel.svelte";
  import { wheelStepper } from "./monthWheel";
  import Icon from "./Icon.svelte";
  import type { Mode } from "./ModeSwitch.svelte";
  import { collectionColor } from "./davcolors";
  import { nextAfterRemoval } from "./format";

  let {
    onmode,
    onsettings = () => {},
    onlock = () => {},
    now = () => new Date(),
  }: {
    onmode: (m: Mode) => void;
    onsettings?: () => void;
    onlock?: () => void;
    /** Nur für Tests. */
    now?: () => Date;
  } = $props();

  type View = "month" | "week" | "day";
  let view = $state<View>("month");
  // #157: Standardansicht aus den Einstellungen; ein Wechsel vor dem Laden
  // hat Vorrang.
  let viewChosen = false;
  function setView(v: View) {
    viewChosen = true;
    view = v;
  }
  let cursor = $state<Date>(startOfDay(new Date()));
  let accounts = $state<api.DavAccount[]>([]);
  let collections = $state<api.DavCollection[]>([]);
  let events = $state<api.EventOccurrence[]>([]);
  let syncing = $state<Set<string>>(new Set());
  let error = $state("");
  let notice = $state("");
  // Rechter Bereich: Termin ansehen oder neu anlegen.
  let panel = $state<{ kind: "item"; id: number; occ?: api.EventOccurrence } | { kind: "new"; day: Date; slot: { start: Date; end: Date } } | null>(null);

  const calendars = $derived(collections.filter((c) => c.kind === "calendar"));
  // Neue Termine nur in eingeschalteten, beschreibbaren Kalendern (keine Abos).
  const canCreate = $derived(calendars.some((c) => c.enabled && !c.readonly));
  const colorOf = (id: number) => collectionColor(collections.find((c) => c.id === id));

  const days = $derived(
    view === "month" ? monthGrid(cursor) : view === "day" ? [cursor] : Array.from({ length: 7 }, (_, i) => addDays(startOfWeek(cursor), i)),
  );
  const range = $derived({ from: epoch(days[0]!), to: epoch(addDays(days[days.length - 1]!, 1)) });

  let loadSeq = 0;
  async function loadEvents() {
    const seq = ++loadSeq;
    const { from, to } = range;
    try {
      const r = await api.davEvents(from, to);
      if (seq === loadSeq) events = r;
    } catch (e) {
      if (seq === loadSeq) error = api.errorText(e);
    }
  }

  async function loadAll() {
    try {
      [accounts, collections] = await Promise.all([api.davListAccounts(), api.davListCollections()]);
    } catch (e) {
      error = api.errorText(e);
    }
    await loadEvents();
  }

  $effect(() => {
    void range;
    void loadEvents();
  });

  // #173: In der Monatsansicht wechselt Scrollen nach oben/unten den Monat
  // (die Knöpfe bleiben). Nicht, solange ein Termin offen ist.
  const wheelStep = wheelStepper();
  function monthWheel(e: WheelEvent) {
    if (panel) return;
    const dir = wheelStep(e);
    if (dir !== 0) move(dir);
  }

  function move(dir: -1 | 1) {
    cursor =
      view === "month"
        ? new Date(cursor.getFullYear(), cursor.getMonth() + dir, 1)
        : addDays(cursor, (view === "day" ? 1 : 7) * dir);
  }

  async function toggle(c: api.DavCollection) {
    try {
      await api.davSetCollectionEnabled(c.id, !c.enabled);
      collections = collections.map((x) => (x.id === c.id ? { ...x, enabled: !c.enabled } : x));
      await loadEvents();
    } catch (e) {
      error = api.errorText(e);
    }
  }

  async function syncAll() {
    error = "";
    for (const a of accounts) {
      try {
        await api.davSync(a.id);
      } catch (e) {
        error = `${a.name}: ${api.errorText(e)}`;
      }
    }
  }

  const eventsOn = (d: Date) => events.filter((e) => onDay(e, d));

  // Wochenansicht: Stundenraster.
  const HOUR = 44;
  const hours = Array.from({ length: 24 }, (_, i) => i);
  // Nur überlappende Termine teilen sich die Breite (#169, dayLayout.ts).
  function lanes(dayEvents: api.EventOccurrence[], d: Date) {
    return layoutDay(
      dayEvents.filter((e) => !e.allDay),
      epoch(startOfDay(d)),
      HOUR,
    );
  }

  // Feature 47: aktuelle Zeit, minütlich (auf die volle Minute) und nach
  // Ruhezustand/Fensterwechsel aktualisiert. Ortszeit des Systems; die
  // Linie steht an der Wanduhrzeit (wie die Stundenbeschriftung).
  const readNow = () => now();
  let clock = $state(readNow());
  const nowMinutes = $derived(clock.getHours() * 60 + clock.getMinutes());
  const nowTop = $derived((nowMinutes / 60) * HOUR);

  let weekScroll = $state<HTMLDivElement | null>(null);
  $effect(() => {
    if (view === "month" || !weekScroll) return;
    void days;
    // Heute sichtbar: zur aktuellen Zeit scrollen, sonst 7 Uhr.
    const top = untrack(() => (days.some((d) => sameDay(d, today)) ? Math.max(0, nowTop - 2 * HOUR) : 7 * HOUR - 12));
    weekScroll.scrollTop = top;
  });

  // Neuer Termin ohne Uhrzeit (Knopf, Monatsansicht): nächste volle Stunde
  // an diesem Tag, eine Stunde lang.
  function newEvent(day?: Date) {
    const d = day ?? cursor;
    const h = Math.min(now().getHours() + 1, 23);
    openSlot(d, h * 60, h * 60 + 60);
  }

  function openSlot(day: Date, start: number, end: number) {
    if (!canCreate) return;
    panel = { kind: "new", day, slot: { start: atMinutes(day, start), end: atMinutes(day, end) } };
  }

  // Stundenraster (Tag/Woche): Klick legt einen Termin mit einer Stunde ab
  // der Position an, Ziehen (ab 5 px) genau über den gezogenen Zeitraum.
  // Raster 15 Minuten; Esc bricht ab. Nicht auf vorhandenen Terminen.
  const SWEEP_MIN_PX = 5;
  let sweep = $state<{ day: Date; from: number; to: number; active: boolean } | null>(null);
  let sweepCol: HTMLElement | null = null;
  let sweepY = 0;

  const minutesAt = (col: HTMLElement, y: number) => ((y - col.getBoundingClientRect().top) / HOUR) * 60;

  function pressHours(e: PointerEvent, d: Date) {
    if (e.button !== 0 || !canCreate || (e.target as HTMLElement).closest("button")) return;
    sweepCol = e.currentTarget as HTMLElement;
    sweepY = e.clientY;
    const m = minutesAt(sweepCol, e.clientY);
    sweep = { day: d, from: m, to: m, active: false };
    window.addEventListener("pointermove", moveSweep);
    window.addEventListener("pointerup", releaseSweep);
    window.addEventListener("pointercancel", endSweep);
    window.addEventListener("keydown", escSweep, true);
  }

  function moveSweep(e: PointerEvent) {
    if (!sweep || !sweepCol) return;
    if (!sweep.active && Math.abs(e.clientY - sweepY) < SWEEP_MIN_PX) return;
    sweep.active = true;
    sweep.to = minutesAt(sweepCol, e.clientY);
  }

  function releaseSweep() {
    const s = sweep;
    endSweep();
    if (!s) return;
    const r = slotMinutes(s.from, s.active ? s.to : null);
    openSlot(s.day, r.start, r.end);
  }

  function escSweep(e: KeyboardEvent) {
    if (e.key === "Escape" && sweep) {
      e.preventDefault();
      e.stopPropagation();
      endSweep();
    }
  }

  function endSweep() {
    sweep = null;
    sweepCol = null;
    window.removeEventListener("pointermove", moveSweep);
    window.removeEventListener("pointerup", releaseSweep);
    window.removeEventListener("pointercancel", endSweep);
    window.removeEventListener("keydown", escSweep, true);
  }
  $effect(() => endSweep);

  const sweepRange = $derived(sweep?.active ? slotMinutes(sweep.from, sweep.to) : null);
  const hm = (m: number) => `${String(Math.floor(m / 60) % 24).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;

  function shortcut(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
    if (e.key === "t" || e.key === "T") cursor = startOfDay(now());
    if ((e.key === "Delete" || e.key === "Backspace") && !e.altKey && !e.ctrlKey && !e.metaKey && panel?.kind === "item") {
      e.preventDefault();
      eventPanel?.requestDelete();
    }
  }
  let eventPanel = $state<{ requestDelete: () => void } | null>(null);

  onMount(() => {
    void loadWorkHours();
    api.calendarViewGet().then(
      (v) => {
        if (!viewChosen && (v === "month" || v === "week" || v === "day")) view = v;
      },
      () => {
        // Ohne Einstellung: Monat.
      },
    );
    clock = now();
    const tickClock = () => (clock = now());
    let every: ReturnType<typeof setInterval> | undefined;
    const first = setTimeout(
      () => {
        tickClock();
        every = setInterval(tickClock, 60_000);
      },
      60_000 - (now().getTime() % 60_000),
    );
    const wake = () => {
      if (document.visibilityState !== "hidden") tickClock();
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("focus", wake);
    cursor = startOfDay(now());
    void loadAll();
    const un = api.onDavSync((e) => {
      const n = new Set(syncing);
      if (e.state === "running") n.add(e.accountId);
      else n.delete(e.accountId);
      syncing = n;
      if (e.state === "error" && e.message) error = e.message;
      if (e.state === "done") void loadAll();
    });
    return () => {
      clearTimeout(first);
      clearInterval(every);
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("focus", wake);
      void un.then((f) => f());
    };
  });

  // Beim Wechsel von Ansicht oder Zeitraum: Zeit neu lesen.
  $effect(() => {
    void view;
    void cursor;
    untrack(() => (clock = now()));
  });

  /** Feature 46: Nach dem Löschen den nächsten Termin der Ansicht (zeitlich
   *  danach, sonst den letzten) öffnen und fokussieren. Mit `start` wurde nur
   *  dieses Vorkommen einer Serie gelöscht (#159). */
  async function afterDelete(id: number, start?: number) {
    notice = "";
    const sorted = [...events].sort((a, b) => a.start - b.start || a.itemId - b.itemId);
    const gone = sorted.flatMap((e, i) => (e.itemId === id && (start === undefined || e.start === start) ? [i] : []));
    const k = nextAfterRemoval(
      sorted.map((_, i) => i),
      gone,
    );
    const target = k === null ? undefined : sorted[k];
    panel = null;
    await loadAll();
    const ev = target && events.find((e) => e.itemId === target.itemId && e.start === target.start);
    if (!ev) return;
    panel = { kind: "item", id: ev.itemId, occ: ev.recurring ? ev : undefined };
    await tick();
    const el = document.querySelector<HTMLElement>(`.main [data-item="${ev.itemId}"][data-start="${ev.start}"]`);
    el?.focus();
    el?.scrollIntoView?.({ block: "nearest" });
  }

  const today = $derived(startOfDay(clock));
  const todayShown = $derived(view !== "month" && days.some((d) => sameDay(d, today)));
</script>

<svelte:window onkeydown={shortcut} />

<div class="calendar">
  <DavSidebar
    mode="calendar"
    kind="calendar"
    {accounts}
    {collections}
    {syncing}
    {onmode}
    ontoggle={toggle}
    onsync={syncAll}
    onnew={() => newEvent()}
    {onsettings}
    {onlock}
  />

  <section class="main" aria-label="Kalender">
    <div class="toolbar" data-tauri-drag-region>
      <h2>{rangeTitle(view, cursor)}</h2>
      <div class="nav">
        <button type="button" class="iconbtn" aria-label={view === "month" ? "Vorheriger Monat" : view === "day" ? "Vorheriger Tag" : "Vorherige Woche"} onclick={() => move(-1)}>
          <Icon name="chevronLeft" />
        </button>
        <button type="button" class="secondary small" onclick={() => (cursor = startOfDay(now()))} title="Heute (T)">Heute</button>
        <button type="button" class="iconbtn" aria-label={view === "month" ? "Nächster Monat" : view === "day" ? "Nächster Tag" : "Nächste Woche"} onclick={() => move(1)}>
          <Icon name="chevronRight" />
        </button>
      </div>
      <div class="seg" role="radiogroup" aria-label="Ansicht">
        <button type="button" role="radio" aria-checked={view === "month"} onclick={() => setView("month")}>Monat</button>
        <button type="button" role="radio" aria-checked={view === "week"} onclick={() => setView("week")}>Woche</button>
        <button type="button" role="radio" aria-checked={view === "day"} onclick={() => setView("day")}>Tag</button>
      </div>
    </div>

    {#if error}<p class="error banner" role="alert">{error}</p>{/if}
    {#if notice}<p class="info banner" role="status">{notice}</p>{/if}

    {#if view === "month"}
      <div class="month" role="grid" aria-label={rangeTitle("month", cursor)} onwheel={monthWheel} data-testid="monat">
        <div class="wd" role="row">
          {#each WEEKDAYS as w (w)}<span role="columnheader">{w}</span>{/each}
        </div>
        {#each [0, 1, 2, 3, 4, 5] as row (row)}
          <div class="week" role="row">
            {#each days.slice(row * 7, row * 7 + 7) as d (d.getTime())}
              {@const list = eventsOn(d)}
              <div
                class="day"
                role="gridcell"
                tabindex="-1"
                class:other={d.getMonth() !== cursor.getMonth()}
                class:today={sameDay(d, today)}
                class:off={!isWorkDay(d, workHours.value)}
                aria-label={`${d.getDate()}. ${isoDate(d)}`}
                onclick={(e) => {
                  // Klick auf freie Fläche des Tages legt an (nicht auf Terminen).
                  if (!(e.target as HTMLElement).closest("button")) newEvent(d);
                }}
                onkeydown={(e) => {
                  if (e.target === e.currentTarget && e.key === "Enter") {
                    e.preventDefault();
                    newEvent(d);
                  }
                }}
              >
                <button type="button" class="num" aria-label={`Neuer Termin am ${d.getDate()}.`} title="Neuer Termin" onclick={() => newEvent(d)}>{d.getDate()}</button>
                {#each list.slice(0, 3) as ev (`${ev.itemId}-${ev.start}`)}
                  <button
                    type="button"
                    class="chip"
                    data-item={ev.itemId}
                    data-start={ev.start}
                    class:allday={ev.allDay}
                    class:sel={panel?.kind === "item" && panel.id === ev.itemId}
                    style:--cal-color={colorOf(ev.collectionId)}
                    onclick={() => (panel = { kind: "item", id: ev.itemId, occ: ev.recurring ? ev : undefined })}
                    title={ev.title}
                  >
                    {#if !ev.allDay}<span class="t">{timeLabel(ev.start)}</span>{/if}
                    <span class="n">{ev.title || "(ohne Titel)"}</span>
                    {#if ev.conflict}<Icon name="warning" size="s" label="Konflikt" />{:else if ev.pending}<Icon name="sync" size="s" label="Wartet auf den Server" />{/if}
                  </button>
                {/each}
                {#if list.length > 3}
                  <button type="button" class="more" onclick={() => { cursor = d; setView("week"); }}>+{list.length - 3} weitere</button>
                {/if}
              </div>
            {/each}
          </div>
        {/each}
      </div>
    {:else}
      <div class="weekview" style:--cols={days.length}>
        <div class="whead">
          <span class="gutter"></span>
          {#each days as d (d.getTime())}
            <div class="wcol-head" class:today={sameDay(d, today)}>
              <span class="wdn">{WEEKDAYS[(d.getDay() + 6) % 7]}</span>
              <button
                type="button"
                class="wdd"
                aria-label={`Neuer Termin am ${WEEKDAYS[(d.getDay() + 6) % 7]}, ${d.getDate()}.`}
                title="Neuer Termin"
                disabled={!canCreate}
                onclick={() => newEvent(d)}>{d.getDate()}</button
              >
              <div class="alld">
                {#each eventsOn(d).filter((e) => e.allDay) as ev (`${ev.itemId}-${ev.start}`)}
                  <button type="button" class="chip allday" data-item={ev.itemId} data-start={ev.start} style:--cal-color={colorOf(ev.collectionId)} onclick={() => (panel = { kind: "item", id: ev.itemId, occ: ev.recurring ? ev : undefined })}>
                    <span class="n">{ev.title || "(ohne Titel)"}</span>
                  </button>
                {/each}
              </div>
            </div>
          {/each}
        </div>
        <div class="wbody" bind:this={weekScroll}>
          <div class="hours" style:--hour={`${HOUR}px`}>
            {#each hours as h (h)}<span class="hl" class:near={todayShown && Math.abs(h * 60 - nowMinutes) < 12}>{String(h).padStart(2, "0")}:00</span>{/each}
            {#if todayShown}
              <span class="nowlabel" style:top={`${nowTop}px`} data-testid="jetzt-zeit"><span class="sr-only">Aktuelle Zeit</span>{" "}{hm(nowMinutes)}</span>
            {/if}
          </div>
          {#each days as d (d.getTime())}
            <!-- Maus: Klick/Ziehen legt an; Tastatur: Datumsknopf im Kopf oder „Neuer Termin“ -->
            <div
              class="wcol"
              class:today={sameDay(d, today)}
              class:creatable={canCreate}
              style:--hour={`${HOUR}px`}
              role="group"
              aria-label={`${WEEKDAYS[(d.getDay() + 6) % 7]}, ${d.getDate()}.`}
              onpointerdown={(e) => pressHours(e, d)}
              data-testid="stunden"
            >
              <!-- #171: außerhalb der Arbeitszeit dunkler -->
              {#each offRanges(d, workHours.value) as [from, to] (from)}
                <div class="offhours" aria-hidden="true" style:top={`${(from / 60) * HOUR}px`} style:height={`${((to - from) / 60) * HOUR}px`} data-testid="ausserhalb-arbeitszeit"></div>
              {/each}
              {#if sweep && sweepRange && sameDay(sweep.day, d)}
                <div
                  class="sweep"
                  aria-hidden="true"
                  style:top={`${(sweepRange.start / 60) * HOUR}px`}
                  style:height={`${((sweepRange.end - sweepRange.start) / 60) * HOUR}px`}
                  data-testid="zeitraum"
                >
                  {hm(sweepRange.start)} – {hm(sweepRange.end)}
                </div>
              {/if}
              {#if sameDay(d, today)}
                <!-- Feature 47: aktuelle Zeit (Text steht in der Stundenspalte) -->
                <div class="nowline" style:top={`${nowTop}px`} aria-hidden="true" data-testid="jetzt-linie"></div>
              {/if}
              {#each lanes(eventsOn(d), d) as p (`${p.e.itemId}-${p.e.start}`)}
                <button
                  type="button"
                  class="block"
                  data-item={p.e.itemId}
                  data-start={p.e.start}
                  class:short={p.height < 34}
                  class:sel={panel?.kind === "item" && panel.id === p.e.itemId}
                  style:--cal-color={colorOf(p.e.collectionId)}
                  style:top={`${p.top}px`}
                  style:height={`${p.height}px`}
                  style:left={`${(p.lane / p.lanes) * 100}%`}
                  style:width={`${100 / p.lanes}%`}
                  onclick={() => (panel = { kind: "item", id: p.e.itemId, occ: p.e.recurring ? p.e : undefined })}
                >
                  <span class="t">{timeLabel(p.e.start)}</span>
                  <span class="n">{p.e.title || "(ohne Titel)"}</span>
                </button>
              {/each}
            </div>
          {/each}
        </div>
      </div>
    {/if}
  </section>

  {#if panel}
    <EventPanel
      bind:this={eventPanel}
      itemId={panel.kind === "item" ? panel.id : null}
      occurrence={panel.kind === "item" ? (panel.occ ?? null) : null}
      day={panel.kind === "new" ? panel.day : null}
      slot={panel.kind === "new" ? panel.slot : null}
      {calendars}
      onclose={() => (panel = null)}
      onnotice={(m) => (notice = m)}
      onchanged={(id) => {
        notice = "";
        panel = id === null ? null : { kind: "item", id };
        void loadAll();
      }}
      ondeleted={(id, start) => void afterDelete(id, start)}
    />
  {/if}
</div>

<style>
  .calendar {
    display: grid;
    grid-template-columns: var(--col-sidebar) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
    background: var(--bg-content);
  }
  .main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .toolbar {
    height: var(--titlebar-h);
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 0 var(--sp-4);
    border-bottom: 1px solid var(--line);
    background: var(--bg-toolbar);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-title);
    font-weight: 600;
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
  }
  .seg {
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-m);
    background: var(--bg-subtle);
  }
  .seg button {
    all: unset;
    padding: 3px 12px;
    border-radius: calc(var(--radius-m) - 2px);
    font-size: var(--fs-s);
    color: var(--text);
    cursor: pointer;
  }
  .seg button[aria-checked="true"] {
    background: var(--bg-content);
    box-shadow: var(--shadow-s);
    font-weight: 600;
  }
  .seg button:focus-visible {
    outline: 2px solid var(--focus);
  }
  .banner {
    margin: var(--sp-2) var(--sp-4) 0;
  }

  /* Monat */
  .month {
    flex: 1;
    display: grid;
    grid-template-rows: auto repeat(6, minmax(0, 1fr));
    min-height: 0;
  }
  .wd,
  .week {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
  }
  .wd span {
    padding: var(--sp-1) var(--sp-2);
    font-size: var(--fs-xs);
    color: var(--text-2);
    text-align: right;
    border-bottom: 1px solid var(--line);
  }
  .day {
    border-right: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
    padding: 2px 4px 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    overflow: hidden;
  }
  .day:nth-child(7) {
    border-right: 0;
  }
  .day.other {
    background: var(--bg-subtle);
  }
  /* Arbeitsfreier Tag (#171). */
  .day.off {
    background-image: linear-gradient(var(--cal-off), var(--cal-off));
  }
  .offhours {
    position: absolute;
    left: 0;
    right: 0;
    background: var(--cal-off);
    pointer-events: none;
  }
  .day.other .num {
    color: var(--text-2);
  }
  .num {
    all: unset;
    align-self: flex-end;
    min-width: 22px;
    height: 22px;
    border-radius: 11px;
    text-align: center;
    line-height: 22px;
    font-size: var(--fs-s);
    color: var(--text);
    cursor: pointer;
  }
  .num:hover {
    background: var(--bg-hover);
  }
  .num:focus-visible {
    outline: 2px solid var(--focus);
  }
  .today .num {
    background: var(--sel-bg);
    color: var(--on-accent);
    font-weight: 600;
  }
  .chip {
    all: unset;
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    padding: 1px 6px 1px 4px;
    border-left: 3px solid var(--cal-color);
    border-radius: 4px;
    font-size: var(--fs-xs);
    line-height: 1.5;
    color: var(--text);
    cursor: pointer;
  }
  .chip.allday {
    background: color-mix(in srgb, var(--cal-color) 18%, var(--bg-content));
  }
  .chip:hover {
    background: var(--bg-hover);
  }
  .chip.allday:hover {
    background: color-mix(in srgb, var(--cal-color) 26%, var(--bg-content));
  }
  .chip.sel {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .chip:focus-visible,
  .block:focus-visible,
  .more:focus-visible {
    outline: 2px solid var(--focus);
  }
  .chip .t {
    color: var(--text-2);
    flex: none;
  }
  .chip.sel .t {
    color: inherit;
  }
  .chip .n {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .more {
    all: unset;
    font-size: var(--fs-xs);
    color: var(--text-2);
    padding-left: 7px;
    cursor: pointer;
  }

  /* Woche */
  .weekview {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .whead {
    display: grid;
    grid-template-columns: 52px repeat(var(--cols, 7), minmax(0, 1fr));
    border-bottom: 1px solid var(--line);
    flex: none;
  }
  .wcol-head {
    padding: var(--sp-1) var(--sp-1) var(--sp-2);
    border-left: 1px solid var(--line);
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .wdn {
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .wdd {
    all: unset;
    justify-self: start;
    padding: 0 var(--sp-1);
    border-radius: var(--radius-s);
    font-size: var(--fs-l);
    font-weight: 600;
    cursor: default;
  }
  .wdd:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  .wdd:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .wcol-head.today .wdd {
    color: var(--accent);
  }
  .alld {
    display: grid;
    gap: 2px;
  }
  .wbody {
    flex: 1;
    overflow-y: auto;
    display: grid;
    grid-template-columns: 52px repeat(var(--cols, 7), minmax(0, 1fr));
  }
  .hours {
    position: relative;
    display: grid;
    grid-auto-rows: var(--hour);
  }
  /* Feature 47: aktuelle Zeit. Über den Terminen, nicht anklickbar. */
  .nowlabel {
    position: absolute;
    right: var(--sp-2);
    z-index: 3;
    transform: translateY(-50%);
    padding: 0 2px;
    background: var(--bg-content);
    color: var(--now);
    font-size: var(--fs-xs);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    line-height: 1.4;
    pointer-events: none;
  }
  .hl.near {
    visibility: hidden;
  }
  .nowline {
    position: absolute;
    left: 0;
    right: 0;
    z-index: 3;
    height: 2px;
    margin-top: -1px;
    background: var(--now);
    pointer-events: none;
  }
  .nowline::before {
    content: "";
    position: absolute;
    left: -5px;
    top: -4px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--now);
  }
  .hl {
    font-size: var(--fs-xs);
    color: var(--text-2);
    text-align: right;
    padding-right: var(--sp-2);
    transform: translateY(-0.6em);
  }
  .hl:first-child {
    visibility: hidden;
  }
  .wcol {
    position: relative;
    height: calc(24 * var(--hour));
    border-left: 1px solid var(--line);
    background-image: linear-gradient(to bottom, var(--line) 1px, transparent 1px);
    background-size: 100% var(--hour);
  }
  .wcol.creatable {
    cursor: cell;
    user-select: none;
  }
  /* Vorschau beim Ziehen eines Zeitraums (ohne Übergänge). */
  .sweep {
    position: absolute;
    left: 2px;
    right: 2px;
    z-index: 2;
    box-sizing: border-box;
    padding: 2px 6px;
    border-radius: 4px;
    border: 1px solid var(--accent);
    background: var(--accent-soft);
    color: var(--text);
    font-size: var(--fs-xs);
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    overflow: hidden;
  }
  .wcol.today {
    background-color: color-mix(in srgb, var(--accent) 6%, transparent);
  }
  .block {
    all: unset;
    position: absolute;
    box-sizing: border-box;
    padding: 2px 6px;
    border-left: 3px solid var(--cal-color);
    border-radius: 4px;
    background: color-mix(in srgb, var(--cal-color) 18%, var(--bg-content));
    font-size: var(--fs-xs);
    line-height: 1.35;
    color: var(--text);
    overflow: hidden;
    cursor: pointer;
    display: flex;
    flex-direction: column;
  }
  .block.short {
    flex-direction: row;
    gap: 4px;
    align-items: center;
    padding-top: 0;
    padding-bottom: 0;
    white-space: nowrap;
  }
  .block.sel {
    background: var(--sel-bg);
    color: var(--on-accent);
  }
  .block .t {
    color: var(--text-2);
  }
  .block.sel .t {
    color: inherit;
  }
  .block .n {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @media (prefers-reduced-motion: no-preference) {
    .chip,
    .block {
      transition: background var(--t-fast);
    }
  }
</style>
