// Feature 47 (#155): Linie der aktuellen Zeit in Tages- und Wochenansicht,
// minütlich aktualisiert; Feature 46: nach dem Löschen eines Termins ist der
// nächste Termin geöffnet. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);
let termine = [
  { itemId: 7, collectionId: 1, title: "Abstimmung", location: "", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
  { itemId: 9, collectionId: 1, title: "Planung", location: "", start: at(10, 14), end: at(10, 15), allDay: false, recurring: false, partial: false, conflict: false },
  { itemId: 8, collectionId: 1, title: "Review", location: "", start: at(7, 9), end: at(7, 10), allDay: false, recurring: false, partial: false, conflict: false },
];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => [
      { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 3 },
    ]),
    davEvents: vi.fn(async () => termine),
    davItem: vi.fn(async (id: number) => ({
      kind: "event", id, collectionId: 1, mine: null,
      server: { summary: `T${id}`, location: "", description: "", allDay: false, start: at(4, 9), end: at(4, 10), startDate: null, endDate: null, recurring: false },
    })),
    davDeleteItem: vi.fn(async (id: number) => {
      termine = termine.filter((t) => t.itemId !== id);
      return "sent";
    }),
    davSetCollectionEnabled: vi.fn(async () => {}),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";

let jetzt = new Date(2026, 11, 4, 8, 0);
const now = () => jetzt;

beforeEach(() => {
  jetzt = new Date(2026, 11, 4, 8, 0);
  vi.clearAllMocks();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("Zeitlinie", () => {
  it("Woche: Linie nur im heutigen Tag an der aktuellen Uhrzeit, Uhrzeit als Text", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByRole("radio", { name: "Woche" }));
    const linien = screen.getAllByTestId("jetzt-linie");
    expect(linien).toHaveLength(1);
    expect(linien[0]!.style.top).toBe(`${8 * 44}px`);
    expect(linien[0]!.getAttribute("aria-hidden")).toBe("true");
    expect(linien[0]!.closest(".wcol")!.classList.contains("today")).toBe(true);
    const zeit = screen.getByTestId("jetzt-zeit");
    expect(zeit.textContent).toBe("Aktuelle Zeit 08:00");
    expect(zeit.style.top).toBe(`${8 * 44}px`);
    // Andere Woche: keine Linie.
    await fireEvent.click(screen.getByRole("button", { name: "Nächste Woche" }));
    expect(screen.queryByTestId("jetzt-linie")).toBeNull();
    expect(screen.queryByTestId("jetzt-zeit")).toBeNull();
  });

  it("Tag: Linie am heutigen Tag; Monat: keine Linie, heutiger Tag markiert", async () => {
    render(Calendar, { onmode: () => {}, now });
    const monat = await screen.findByRole("grid");
    expect(screen.queryByTestId("jetzt-linie")).toBeNull();
    expect(monat.querySelectorAll(".day.today")).toHaveLength(1);
    expect(monat.querySelector(".day.today")!.getAttribute("aria-label")).toContain("2026-12-04");
    await fireEvent.click(screen.getByRole("radio", { name: "Tag" }));
    expect(screen.getAllByTestId("jetzt-linie")).toHaveLength(1);
  });

  it("aktualisiert sich jede Minute und nach dem Aufwachen ohne Neustart", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "setInterval", "clearTimeout", "clearInterval"] });
    jetzt = new Date(2026, 11, 4, 8, 0, 30);
    render(Calendar, { onmode: () => {}, now });
    await vi.advanceTimersByTimeAsync(0);
    await fireEvent.click(screen.getByRole("radio", { name: "Woche" }));
    expect(screen.getByTestId("jetzt-zeit").textContent).toContain("08:00");
    // Volle Minute: erste Aktualisierung nach 30 s.
    jetzt = new Date(2026, 11, 4, 8, 1, 0);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(screen.getByTestId("jetzt-zeit").textContent).toContain("08:01");
    expect(parseFloat(screen.getByTestId("jetzt-linie").style.top)).toBeCloseTo((8 + 1 / 60) * 44, 1);
    jetzt = new Date(2026, 11, 4, 8, 2, 0);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(screen.getByTestId("jetzt-zeit").textContent).toContain("08:02");
    // Nach Ruhezustand: Fenster bekommt den Fokus zurück.
    jetzt = new Date(2026, 11, 4, 13, 45, 10);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByTestId("jetzt-zeit").textContent).toContain("13:45");
    // Mitternacht: der neue Tag wird „heute“.
    jetzt = new Date(2026, 11, 5, 0, 1, 0);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByTestId("jetzt-linie").closest(".wcol")!.getAttribute("aria-label")).toContain("5.");
  });
});

describe("Löschen", () => {
  it("nach dem Löschen eines Termins ist der zeitlich nächste geöffnet", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    await screen.findByTestId("termin-loeschen");
    await fireEvent.keyDown(window, { key: "Delete" });
    await fireEvent.keyDown(window, { key: "Delete" });
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(7));
    // Nächster Termin zeitlich: Review am 7. (nicht Planung am 10.).
    await waitFor(() => expect(api.davItem).toHaveBeenLastCalledWith(8));
    await waitFor(() => expect(document.activeElement?.getAttribute("data-item")).toBe("8"));
  });
});
