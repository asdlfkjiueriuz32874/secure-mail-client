// Erscheinungsbild: "system" (Standard) folgt prefers-color-scheme live,
// "light" und "dark" haben Vorrang vor der Systemerkennung.

export type ThemePref = "system" | "light" | "dark";
export type Theme = "light" | "dark";

export const THEME_PREFS: ThemePref[] = ["system", "light", "dark"];

export function isThemePref(v: unknown): v is ThemePref {
  return v === "system" || v === "light" || v === "dark";
}

/** Aktives Erscheinungsbild: manuelle Wahl vor Systemerkennung. */
export function resolveTheme(pref: ThemePref, systemDark: boolean): Theme {
  if (pref === "light" || pref === "dark") return pref;
  return systemDark ? "dark" : "light";
}

/** Setzt das Erscheinungsbild am <html>-Element; alle Tokens schalten per CSS um. */
export function applyTheme(theme: Theme, root: HTMLElement = document.documentElement): void {
  if (root.dataset.theme !== theme) root.dataset.theme = theme;
}

const QUERY = "(prefers-color-scheme: dark)";

function media(): MediaQueryList | null {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(QUERY) : null;
}

export function systemPrefersDark(): boolean {
  return media()?.matches ?? false;
}

/**
 * Wendet die Wahl an und folgt im Zustand "system" live dem Betriebssystem.
 * `getPref` wird bei jedem Systemwechsel neu gelesen; eine manuelle Wahl
 * bleibt unberührt. Gibt eine Abmeldefunktion zurück.
 */
export function followTheme(getPref: () => ThemePref, mq: MediaQueryList | null = media()): () => void {
  const update = () => applyTheme(resolveTheme(getPref(), mq?.matches ?? false));
  update();
  if (!mq) return () => {};
  const onChange = () => {
    if (getPref() === "system") update();
  };
  mq.addEventListener("change", onChange);
  return () => mq.removeEventListener("change", onChange);
}
