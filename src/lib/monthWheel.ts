// #173: Monatsansicht per Mausrad/Scrollen wechseln. Ein Schritt je Geste:
// Mausrad (Rasten) und Trackpad (viele kleine Werte, Nachlauf) werden
// gesammelt, bis die Schwelle erreicht ist; danach ruht die Erkennung, bis
// die Geste endet (Pause) oder die Sperrzeit abgelaufen ist.

export interface WheelLike {
  deltaX: number;
  deltaY: number;
  /** 0 Pixel, 1 Zeilen, 2 Seiten (WheelEvent.deltaMode). */
  deltaMode: number;
  ctrlKey?: boolean;
}

export interface WheelOptions {
  /** Gesammelte Strecke in Pixeln bis zum Wechsel. */
  threshold?: number;
  /** Pause, nach der eine neue Geste beginnt (ms). */
  gapMs?: number;
  /** Höchste Sperre nach einem Wechsel (ms). */
  lockMs?: number;
  now?: () => number;
}

const LINE_PX = 16;
const PAGE_PX = 400;

/** Liefert je Ereignis -1 (vorheriger Monat), 1 (nächster) oder 0. */
export function wheelStepper(opts: WheelOptions = {}): (e: WheelLike) => -1 | 0 | 1 {
  const threshold = opts.threshold ?? 50;
  const gapMs = opts.gapMs ?? 180;
  const lockMs = opts.lockMs ?? 500;
  const now = opts.now ?? (() => Date.now());
  let sum = 0;
  let last = -Infinity;
  let lockedAt: number | null = null;
  return (e) => {
    const t = now();
    const gap = t - last;
    last = t;
    // Zoomen (Strg + Rad, Trackpad-Zoom) und waagrechte Gesten nie.
    if (e.ctrlKey) return 0;
    const unit = e.deltaMode === 1 ? LINE_PX : e.deltaMode === 2 ? PAGE_PX : 1;
    const dy = e.deltaY * unit;
    if (Math.abs(e.deltaX * unit) > Math.abs(dy)) return 0;
    if (lockedAt !== null) {
      if (gap < gapMs && t - lockedAt < lockMs) return 0;
      lockedAt = null;
      sum = 0;
    }
    if (gap >= gapMs) sum = 0;
    // Richtungswechsel beginnt neu.
    if (sum !== 0 && Math.sign(dy) !== Math.sign(sum)) sum = 0;
    sum += dy;
    if (Math.abs(sum) < threshold) return 0;
    const dir = sum > 0 ? 1 : -1;
    sum = 0;
    lockedAt = t;
    return dir;
  };
}
