// Arbeitszeit im Kalender (#171). Der Wert liegt im Tresor; der Kalender
// zeigt Zeit außerhalb dunkler (Woche/Tag) und arbeitsfreie Tage dunkler
// (Monat).
import * as api from "./api";

export const DEFAULT_WORK_HOURS: api.WorkHours = { enabled: true, start: 8 * 60, end: 17 * 60, days: [1, 2, 3, 4, 5] };

export const workHours = $state<{ value: api.WorkHours }>({ value: { ...DEFAULT_WORK_HOURS } });

export async function loadWorkHours(): Promise<void> {
  try {
    workHours.value = await api.workHoursGet();
  } catch {
    workHours.value = { ...DEFAULT_WORK_HOURS };
  }
}

export async function saveWorkHours(v: api.WorkHours): Promise<void> {
  workHours.value = await api.workHoursSet(v);
}

/** ISO-Wochentag (1 = Montag … 7 = Sonntag). */
export function isoDay(d: Date): number {
  return ((d.getDay() + 6) % 7) + 1;
}

/** Arbeitstag nach der Einstellung (ausgeschaltet: jeder Tag). */
export function isWorkDay(d: Date, wh: api.WorkHours): boolean {
  return !wh.enabled || wh.days.includes(isoDay(d));
}

/**
 * Zeiträume außerhalb der Arbeitszeit an einem Tag, in Minuten seit
 * Mitternacht [von, bis). Ausgeschaltet: keine; arbeitsfreier Tag: ganzer Tag.
 */
export function offRanges(d: Date, wh: api.WorkHours): [number, number][] {
  if (!wh.enabled) return [];
  if (!wh.days.includes(isoDay(d))) return [[0, 1440]];
  const out: [number, number][] = [];
  if (wh.start > 0) out.push([0, wh.start]);
  if (wh.end < 1440) out.push([wh.end, 1440]);
  return out;
}

/** „08:30“ ↔ Minuten. */
export function toTime(min: number): string {
  if (min >= 1440) return "24:00";
  return `${String(Math.floor(min / 60)).padStart(2, "0")}:${String(min % 60).padStart(2, "0")}`;
}
export function fromTime(s: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(s.trim());
  if (!m) return null;
  const h = Number(m[1]);
  const mi = Number(m[2]);
  if (mi > 59 || h > 24 || (h === 24 && mi > 0)) return null;
  return h * 60 + mi;
}
