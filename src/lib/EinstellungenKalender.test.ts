// #157: Reiter Kalender und Kontakte in den Einstellungen; Standardansicht
// des Kalenders (Monat, Woche, Tag). Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let gespeichert: "month" | "week" | "day" | null = null;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    appInfo: vi.fn(async () => ({ version: "0.0.0", runId: null, commit: null })),
    calendarViewGet: vi.fn(async () => gespeichert ?? "month"),
    calendarViewSet: vi.fn(async (v: "month" | "week" | "day") => {
      gespeichert = v;
      return v;
    }),
    davListAccounts: vi.fn(async () => []),
    davListCollections: vi.fn(async () => []),
    davEvents: vi.fn(async () => []),
    davLocalGet: vi.fn(async () => false),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";
import Settings from "./Settings.svelte";

const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => {
  gespeichert = null;
  vi.clearAllMocks();
});
afterEach(cleanup);

describe("Einstellungen → Kalender", () => {
  it("Reiter Kalender mit Standardansicht und den Kalender-/Kontaktkonten", async () => {
    render(Settings, { autoLockMinutes: 15 });
    await fireEvent.click(screen.getByRole("tab", { name: "Kalender" }));
    const gruppe = await screen.findByRole("radiogroup", { name: "Ansicht" });
    await waitFor(() => expect((screen.getByTestId("kalender-ansicht-month") as HTMLInputElement).checked).toBe(true));
    expect([...gruppe.querySelectorAll("label")].map((l) => l.textContent?.trim())).toEqual(["Monat", "Woche", "Tag"]);
    expect(screen.getByRole("list", { name: "Kalender- und Kontaktkonten" })).toBeTruthy();

    await fireEvent.click(screen.getByTestId("kalender-ansicht-week"));
    await waitFor(() => expect(api.calendarViewSet).toHaveBeenCalledWith("week"));
    expect((screen.getByTestId("kalender-ansicht-week") as HTMLInputElement).checked).toBe(true);
  });

  it("Fehler beim Speichern: vorherige Wahl bleibt, Meldung erscheint", async () => {
    gespeichert = "day";
    vi.mocked(api.calendarViewSet).mockRejectedValueOnce("Tresor gesperrt");
    render(Settings, { autoLockMinutes: 15, initialTab: "kalender" });
    await waitFor(() => expect((screen.getByTestId("kalender-ansicht-day") as HTMLInputElement).checked).toBe(true));
    await fireEvent.click(screen.getByTestId("kalender-ansicht-month"));
    expect((await screen.findByText("Tresor gesperrt")).getAttribute("role")).toBe("alert");
    expect((screen.getByTestId("kalender-ansicht-day") as HTMLInputElement).checked).toBe(true);
    expect(gespeichert).toBe("day");
  });

  it("Reiter Kontakte: Hinweis „folgt“, Sprung zu den Kontaktkonten", async () => {
    render(Settings, { autoLockMinutes: 15 });
    await fireEvent.click(screen.getByRole("tab", { name: "Kontakte" }));
    expect(screen.getByTestId("kontakte-folgt").getAttribute("aria-disabled")).toBe("true");
    await fireEvent.click(screen.getByTestId("zu-kontaktkonten"));
    expect(screen.getByRole("tab", { name: "Kalender" }).getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement?.id).toBe("tab-kalender");
  });

  it("Pfeiltasten wechseln auch über die neuen Reiter", async () => {
    render(Settings, { autoLockMinutes: 15 });
    const konten = screen.getByRole("tab", { name: "Konten" });
    konten.focus();
    await fireEvent.keyDown(konten, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "Kalender" }).getAttribute("aria-selected")).toBe("true");
    await fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "Kontakte" }).getAttribute("aria-selected")).toBe("true");
  });
});

describe("Kalender öffnet in der Standardansicht", () => {
  it.each([
    ["month", "Monat"],
    ["week", "Woche"],
    ["day", "Tag"],
  ] as const)("%s", async (v, name) => {
    gespeichert = v;
    render(Calendar, { onmode: () => {}, now });
    await waitFor(() => expect(screen.getByRole("radio", { name }).getAttribute("aria-checked")).toBe("true"));
  });

  it("ohne lesbare Einstellung: Monat", async () => {
    vi.mocked(api.calendarViewGet).mockRejectedValueOnce("Tresor gesperrt");
    render(Calendar, { onmode: () => {}, now });
    await screen.findByRole("grid");
    expect(screen.getByRole("radio", { name: "Monat" }).getAttribute("aria-checked")).toBe("true");
  });

  it("ein Wechsel vor dem Laden der Einstellung hat Vorrang", async () => {
    gespeichert = "day";
    let freigeben: () => void = () => {};
    vi.mocked(api.calendarViewGet).mockImplementationOnce(
      () => new Promise((r) => (freigeben = () => r("day"))),
    );
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(screen.getByRole("radio", { name: "Woche" }));
    freigeben();
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.getByRole("radio", { name: "Woche" }).getAttribute("aria-checked")).toBe("true");
  });

  it("Wechsel im Kalender ändert die gespeicherte Standardansicht nicht", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByRole("radio", { name: "Tag" }));
    expect(api.calendarViewSet).not.toHaveBeenCalled();
  });
});
