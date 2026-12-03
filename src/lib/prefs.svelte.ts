// Oberflächenzustand mit Persistenz über den Rust-Kern (UI-PERSISTENZ):
// Erscheinungsbild, Breite der Nachrichtenliste, eingeklappter Lesebereich
// in der App-Konfiguration; die zuletzt gewählte Nachricht im Tresor.
import * as api from "./api";
import { applyTheme, isThemePref, resolveTheme, systemPrefersDark, type ThemePref } from "./theme";

export const LIST_MIN = 280;
export const LIST_MAX = 600;
export const LIST_DEFAULT = 340;

/** Breite auf den zulässigen Bereich begrenzen (ganze Pixel). */
export function clampWidth(w: number): number {
  if (!Number.isFinite(w)) return LIST_DEFAULT;
  return Math.round(Math.min(LIST_MAX, Math.max(LIST_MIN, w)));
}

const SAVE_DELAY = 400;

export class UiPrefs {
  theme = $state<ThemePref>("system");
  listWidth = $state(LIST_DEFAULT);
  readerCollapsed = $state(false);
  loaded = $state(false);
  #timer: ReturnType<typeof setTimeout> | null = null;

  /** Lädt die gespeicherten Werte; bei Fehlern gelten die Standardwerte. */
  async load(): Promise<void> {
    try {
      const p = await api.uiPreferencesGet();
      this.theme = isThemePref(p.theme) ? p.theme : "system";
      this.listWidth = clampWidth(p.listWidth);
      this.readerCollapsed = !!p.readerCollapsed;
    } catch {
      // Standardwerte behalten.
    }
    this.loaded = true;
    applyTheme(resolveTheme(this.theme, systemPrefersDark()));
  }

  #snapshot(): api.UiPreferences {
    return { theme: this.theme, listWidth: this.listWidth, readerCollapsed: this.readerCollapsed };
  }

  /** Speichert gebündelt (z. B. während eines Zieh-Vorgangs nur am Ende). */
  save(immediate = false): Promise<void> {
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = null;
    const run = async () => {
      try {
        await api.uiPreferencesSet(this.#snapshot());
      } catch {
        // Nicht kritisch: Darstellung bleibt für diese Sitzung erhalten.
      }
    };
    if (immediate) return run();
    return new Promise((resolve) => {
      this.#timer = setTimeout(() => void run().then(resolve), SAVE_DELAY);
    });
  }

  setTheme(t: ThemePref): Promise<void> {
    this.theme = t;
    applyTheme(resolveTheme(t, systemPrefersDark()));
    return this.save(true);
  }

  /** `commit`: am Ende eines Zieh-Vorgangs oder nach Tastatureingabe speichern. */
  setListWidth(w: number, commit = true): void {
    this.listWidth = clampWidth(w);
    if (commit) void this.save();
  }

  resetListWidth(): void {
    this.setListWidth(LIST_DEFAULT);
  }

  setReaderCollapsed(v: boolean): void {
    this.readerCollapsed = v;
    void this.save(true);
  }

  toggleReader(): void {
    this.setReaderCollapsed(!this.readerCollapsed);
  }
}

export const prefs = new UiPrefs();
