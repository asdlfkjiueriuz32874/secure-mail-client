// Farben für Kalender und Adressbücher (Feature 29). Die Werte stehen als
// CSS-Variablen `--cal-<name>` in app.css (hell/dunkel, kontrastgeprüft).
import type { DavCollection } from "./api";

export const COLOR_KEYS = ["red", "orange", "yellow", "green", "blue", "purple", "brown", "graphite"] as const;
export type ColorKey = (typeof COLOR_KEYS)[number];

export const COLOR_LABELS: Record<ColorKey, string> = {
  red: "Rot",
  orange: "Orange",
  yellow: "Gelb",
  green: "Grün",
  blue: "Blau",
  purple: "Lila",
  brown: "Braun",
  graphite: "Graphit",
};

export function isColorKey(k: unknown): k is ColorKey {
  return typeof k === "string" && (COLOR_KEYS as readonly string[]).includes(k);
}

/** Vorschlag aus der Palette, wenn weder Wahl noch Serverfarbe vorliegt. */
export function suggestedKey(id: number): ColorKey {
  const n = COLOR_KEYS.length;
  return COLOR_KEYS[((Math.trunc(id) % n) + n) % n]!;
}

/** Serverfarbe nur als `#rrggbb` übernehmen (prüft auch der Kern). */
const HEX = /^#[0-9a-fA-F]{6}$/;

/**
 * Anzeigefarbe einer Sammlung: Wahl auf diesem Gerät, sonst Farbe vom
 * Server, sonst Vorschlag aus der Palette; unbekannt: Akzentfarbe.
 */
export function collectionColor(c: Pick<DavCollection, "id" | "color" | "colorKey"> | null | undefined): string {
  if (!c) return "var(--accent)";
  if (isColorKey(c.colorKey)) return `var(--cal-${c.colorKey})`;
  if (c.color && HEX.test(c.color)) return c.color;
  return `var(--cal-${suggestedKey(c.id)})`;
}

/** Farbe eines Labels oder `null` (grau). */
export function labelColor(l: { color?: string | null } | undefined): string | null {
  return l && isColorKey(l.color) ? `var(--cal-${l.color})` : null;
}

/** Reihenfolge der automatischen Kontofarben (Feature 39); Blau nicht zuerst,
 *  weil Auswahl und Ungelesen-Punkt in der Akzentfarbe Blau erscheinen. */
const ACCOUNT_ORDER: ColorKey[] = ["green", "purple", "orange", "blue", "red", "brown", "yellow", "graphite"];

/** Kontofarbe: Wahl auf diesem Gerät, sonst nach Position des Kontos. */
export function accountColorKey(index: number, chosen: string | null | undefined): ColorKey {
  if (isColorKey(chosen)) return chosen;
  const n = ACCOUNT_ORDER.length;
  return ACCOUNT_ORDER[((Math.trunc(index) % n) + n) % n]!;
}
