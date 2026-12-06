// Datumsrechnung für Kalenderansichten (Ortszeit, Woche beginnt Montag).

export const WEEKDAYS = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
export const MONTH_NAMES = [
  "Januar", "Februar", "März", "April", "Mai", "Juni",
  "Juli", "August", "September", "Oktober", "November", "Dezember",
];

/** Mitternacht (Ortszeit) des Tages. */
export function startOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

export function addDays(d: Date, n: number): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + n, d.getHours(), d.getMinutes());
}

/** Montag der Woche. */
export function startOfWeek(d: Date): Date {
  const day = (d.getDay() + 6) % 7;
  return addDays(startOfDay(d), -day);
}

/** 42 Tage (6 Wochen) der Monatsansicht, beginnend am Montag. */
export function monthGrid(d: Date): Date[] {
  const first = new Date(d.getFullYear(), d.getMonth(), 1);
  const start = startOfWeek(first);
  return Array.from({ length: 42 }, (_, i) => addDays(start, i));
}

export function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

export const epoch = (d: Date): number => Math.floor(d.getTime() / 1000);

/** `YYYY-MM-DD` in Ortszeit. */
export function isoDate(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** `HH:MM` in Ortszeit. */
export function isoTime(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** Datum und Uhrzeit aus Formularfeldern (Ortszeit) → Sekunden; NaN bei Fehler. */
export function fromInputs(date: string, time: string): number {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  const t = /^(\d{2}):(\d{2})$/.exec(time);
  if (!m || !t) return NaN;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]), Number(t[1]), Number(t[2]));
  return epoch(d);
}

/** Überschneidet ein Termin den Tag? (Ende exklusiv) */
export function onDay(ev: { start: number; end: number }, day: Date): boolean {
  const s = epoch(startOfDay(day));
  const e = epoch(addDays(startOfDay(day), 1));
  const end = Math.max(ev.end, ev.start + 1);
  return ev.start < e && end > s;
}

/** Uhrzeit für Termine („09:30“). */
export const timeLabel = (ts: number): string => isoTime(new Date(ts * 1000));

/** Titel der Ansicht: „Dezember 2026“ bzw. „30. Nov. – 6. Dez. 2026“. */
export function rangeTitle(view: "month" | "week" | "day", d: Date): string {
  if (view === "month") return `${MONTH_NAMES[d.getMonth()]} ${d.getFullYear()}`;
  if (view === "day") return `${WEEKDAYS[(d.getDay() + 6) % 7]}, ${d.getDate()}. ${MONTH_NAMES[d.getMonth()]} ${d.getFullYear()}`;
  const s = startOfWeek(d);
  const e = addDays(s, 6);
  const short = (x: Date) => `${x.getDate()}. ${MONTH_NAMES[x.getMonth()]!.slice(0, 3)}.`;
  return `${short(s)} – ${short(e)} ${e.getFullYear()}`;
}

/** Zeitraum für eine Terminangabe in der Detailansicht. */
export function whenLabel(v: { allDay: boolean; start: number; end: number; startDate: string | null; endDate: string | null }): string {
  const fmt = (d: Date) => `${WEEKDAYS[(d.getDay() + 6) % 7]}, ${d.getDate()}. ${MONTH_NAMES[d.getMonth()]} ${d.getFullYear()}`;
  if (v.allDay && v.startDate) {
    const s = new Date(`${v.startDate}T00:00`);
    const last = v.endDate ? addDays(new Date(`${v.endDate}T00:00`), -1) : s;
    return sameDay(s, last) ? `${fmt(s)}, ganztägig` : `${fmt(s)} – ${fmt(last)}, ganztägig`;
  }
  const s = new Date(v.start * 1000);
  const e = new Date(v.end * 1000);
  return sameDay(s, e)
    ? `${fmt(s)}, ${isoTime(s)}–${isoTime(e)}`
    : `${fmt(s)}, ${isoTime(s)} – ${fmt(e)}, ${isoTime(e)}`;
}

/** Uhrzeit (Minuten ab Mitternacht) an einem Tag; 1440 = Mitternacht danach. */
export function atMinutes(day: Date, minutes: number): Date {
  const d = startOfDay(day);
  d.setMinutes(minutes);
  return d;
}

/** Zeitraum aus Klick (eine Position) oder Ziehen (zwei Positionen) im
 *  Stundenraster, in Minuten ab Mitternacht. Klick: ab der Position auf
 *  `step` abgerundet, Dauer `dflt`. Ziehen: Beginn abgerundet, Ende
 *  gerundet, mindestens ein Schritt. Immer innerhalb des Tages. */
export function slotMinutes(from: number, to: number | null, step = 15, dflt = 60): { start: number; end: number } {
  const clamp = (m: number) => Math.min(Math.max(m, 0), 1440);
  if (to === null) {
    const start = Math.min(Math.floor(clamp(from) / step) * step, 1440 - step);
    return { start, end: Math.min(start + dflt, 1440) };
  }
  const lo = clamp(Math.min(from, to));
  const hi = clamp(Math.max(from, to));
  const start = Math.min(Math.floor(lo / step) * step, 1440 - step);
  const end = Math.min(Math.max(Math.round(hi / step) * step, start + step), 1440);
  return { start, end };
}
