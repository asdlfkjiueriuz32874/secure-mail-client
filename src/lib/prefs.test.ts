// Persistenz der Darstellung über die (gemockte) Kern-Schnittstelle:
// Erscheinungsbild, Breite der Nachrichtenliste, eingeklappter Lesebereich.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    uiPreferencesGet: vi.fn(async () => ({ theme: "dark", listWidth: 420, readerCollapsed: true })),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
  };
});

import * as api from "./api";
import { clampWidth, LIST_DEFAULT, LIST_MAX, LIST_MIN, UiPrefs } from "./prefs.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(() => vi.useRealTimers());

describe("Darstellungseinstellungen", () => {
  it("Breite bleibt zwischen Min und Max", () => {
    expect(clampWidth(100)).toBe(LIST_MIN);
    expect(clampWidth(5000)).toBe(LIST_MAX);
    expect(clampWidth(333.6)).toBe(334);
    expect(clampWidth(Number.NaN)).toBe(LIST_DEFAULT);
  });

  it("lädt gespeicherte Werte und setzt das Erscheinungsbild", async () => {
    const p = new UiPrefs();
    await p.load();
    expect(p.theme).toBe("dark");
    expect(p.listWidth).toBe(420);
    expect(p.readerCollapsed).toBe(true);
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("ungültige gespeicherte Werte werden ersetzt bzw. begrenzt", async () => {
    vi.mocked(api.uiPreferencesGet).mockResolvedValueOnce({ theme: "lila" as never, listWidth: 9999, readerCollapsed: false });
    const p = new UiPrefs();
    await p.load();
    expect(p.theme).toBe("system");
    expect(p.listWidth).toBe(LIST_MAX);
  });

  it("ohne Kern (Fehler) gelten die Standardwerte", async () => {
    vi.mocked(api.uiPreferencesGet).mockRejectedValueOnce("nicht verfügbar");
    const p = new UiPrefs();
    await p.load();
    expect(p.theme).toBe("system");
    expect(p.listWidth).toBe(LIST_DEFAULT);
    expect(p.readerCollapsed).toBe(false);
  });

  it("Erscheinungsbild wird sofort gespeichert", async () => {
    const p = new UiPrefs();
    await p.setTheme("light");
    expect(api.uiPreferencesSet).toHaveBeenCalledWith({ theme: "light", listWidth: LIST_DEFAULT, readerCollapsed: false });
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("Breite: während des Ziehens nicht speichern, am Ende gebündelt", async () => {
    vi.useFakeTimers();
    const p = new UiPrefs();
    p.setListWidth(350, false);
    p.setListWidth(360, false);
    expect(api.uiPreferencesSet).not.toHaveBeenCalled();
    p.setListWidth(700, true);
    expect(p.listWidth).toBe(LIST_MAX);
    await vi.advanceTimersByTimeAsync(500);
    expect(api.uiPreferencesSet).toHaveBeenCalledTimes(1);
    expect(api.uiPreferencesSet).toHaveBeenCalledWith(expect.objectContaining({ listWidth: LIST_MAX }));
    p.resetListWidth();
    await vi.advanceTimersByTimeAsync(500);
    expect(api.uiPreferencesSet).toHaveBeenLastCalledWith(expect.objectContaining({ listWidth: LIST_DEFAULT }));
  });

  it("Klapp-Zustand wird gespeichert und die Breite bleibt erhalten", async () => {
    const p = new UiPrefs();
    p.setListWidth(480, false);
    p.toggleReader();
    expect(p.readerCollapsed).toBe(true);
    expect(api.uiPreferencesSet).toHaveBeenLastCalledWith({ theme: "system", listWidth: 480, readerCollapsed: true });
    p.toggleReader();
    expect(p.listWidth).toBe(480);
    expect(api.uiPreferencesSet).toHaveBeenLastCalledWith({ theme: "system", listWidth: 480, readerCollapsed: false });
  });
});
