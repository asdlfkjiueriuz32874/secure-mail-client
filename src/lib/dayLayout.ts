// Tagesspalte im Stundenraster (Woche/Tag): Lage der Termine (#169).
//
// Nur Termine, die sich zeitlich überschneiden, teilen sich die Breite.
// Dazu werden die Termine in Gruppen zerlegt: Eine Gruppe läuft, solange der
// nächste Termin vor dem spätesten Ende der Gruppe beginnt. Innerhalb einer
// Gruppe bekommt jeder Termin die erste freie Spur; die Spurzahl gilt nur
// für diese Gruppe. Termine außerhalb jeder Überschneidung haben die volle
// Breite. Anliegende Termine (Ende = Beginn) überschneiden sich nicht.

export interface Timed {
  start: number;
  end: number;
}

export interface Placed<T> {
  e: T;
  /** Abstand und Höhe in Pixeln. */
  top: number;
  height: number;
  /** Spur und Spurzahl der Gruppe. */
  lane: number;
  lanes: number;
}

/** Mindestdauer eines Termins im Raster (15 min) und Mindesthöhe in px. */
const MIN_SECONDS = 900;
const MIN_HEIGHT = 18;

export function layoutDay<T extends Timed>(items: readonly T[], dayStart: number, hourPx: number): Placed<T>[] {
  const dayEnd = dayStart + 86400;
  const spans = items
    .map((e) => {
      const s = Math.max(e.start, dayStart);
      const en = Math.min(Math.max(e.end, e.start + MIN_SECONDS), dayEnd);
      return { e, s, en };
    })
    .filter((x) => x.en > x.s)
    // Früher zuerst, bei gleichem Beginn der längere zuerst.
    .sort((a, b) => a.s - b.s || b.en - a.en);

  const out: Placed<T>[] = [];
  let group: Placed<T>[] = [];
  let ends: number[] = [];
  let groupEnd = -Infinity;
  const close = () => {
    for (const p of group) p.lanes = ends.length;
    group = [];
    ends = [];
  };
  for (const { e, s, en } of spans) {
    if (s >= groupEnd) {
      close();
      groupEnd = -Infinity;
    }
    let lane = ends.findIndex((x) => x <= s);
    if (lane < 0) {
      lane = ends.length;
      ends.push(en);
    } else ends[lane] = en;
    groupEnd = Math.max(groupEnd, en);
    const p: Placed<T> = {
      e,
      top: ((s - dayStart) / 3600) * hourPx,
      height: Math.max(((en - s) / 3600) * hourPx, MIN_HEIGHT),
      lane,
      lanes: 0,
    };
    group.push(p);
    out.push(p);
  }
  close();
  return out;
}
