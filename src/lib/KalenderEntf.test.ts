// Kalender: Monatsansicht, Termin ansehen, schreibgeschützte Wiederholungen,
// Konflikt mit beiden Fassungen, Anlegen mit Prüfung der Eingaben.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);

const ansicht = (o: Partial<Record<string, unknown>> = {}) => ({
  summary: "Abstimmung", location: "Raum 2", description: "", allDay: false,
  start: at(4, 9), end: at(4, 10), startDate: null, endDate: null, recurring: false, ...o,
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => [
      { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 3 },
      { id: 2, accountId: "d1", kind: "addressbook", name: "Kontakte", color: null, enabled: true, count: 0 },
    ]),
    davEvents: vi.fn(async () => [
      { itemId: 7, collectionId: 1, title: "Abstimmung", location: "Raum 2", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
      { itemId: 8, collectionId: 1, title: "Stand-up", location: "", start: at(7, 9), end: at(7, 9, 15), allDay: false, recurring: true, partial: false, conflict: false },
      { itemId: 10, collectionId: 1, title: "Offline", location: "", start: at(11, 9), end: at(11, 10), allDay: false, recurring: false, partial: false, conflict: false, pending: true },
      { itemId: 9, collectionId: 1, title: "Planung", location: "", start: at(10, 14), end: at(10, 15), allDay: false, recurring: false, partial: false, conflict: true },
    ]),
    davItem: vi.fn(async (id: number) => {
      if (id === 8) return { kind: "event", id, collectionId: 1, server: ansicht({ summary: "Stand-up", recurring: true }), mine: null };
      if (id === 10) return { kind: "event", id, collectionId: 1, server: ansicht({ summary: "Offline" }), mine: null, pending: "update", pendingError: "Keine Verbindung zum Server." };
      if (id === 9) return { kind: "event", id, collectionId: 1, server: ansicht({ summary: "Serverfassung" }), mine: ansicht({ summary: "Meine Fassung" }) };
      return { kind: "event", id, collectionId: 1, server: ansicht(), mine: null };
    }),
    davSaveEvent: vi.fn(async () => ({ id: 7, outcome: "merged" })),
    davDiscardPending: vi.fn(async () => {}),
    davResolveConflict: vi.fn(async () => "sent"),
    davDeleteItem: vi.fn(async () => {}),
    davSetCollectionEnabled: vi.fn(async () => {}),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";

const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => vi.mocked(api.davDeleteItem).mockClear());
afterEach(cleanup);

// Kalender: Entf löscht den gewählten Termin erst nach Bestätigung; in
// Eingabefeldern wirkt Entf normal.
describe("Kalender: Entf", () => {
  it("fragt nach und löscht beim zweiten Druck", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    await screen.findByTestId("termin-loeschen");
    await fireEvent.keyDown(window, { key: "Delete" });
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    expect(screen.getByTestId("termin-loeschen").textContent).toContain("Löschen bestätigen");
    await fireEvent.keyDown(window, { key: "Delete" });
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(7));
  });

  it("ohne gewählten Termin und in Eingabefeldern nichts", async () => {
    render(Calendar, { onmode: () => {}, now });
    await screen.findByText("Abstimmung");
    await fireEvent.keyDown(window, { key: "Delete" });
    await fireEvent.click(screen.getByText("Abstimmung"));
    await screen.findByTestId("termin-loeschen");
    const feld = document.createElement("input");
    document.body.appendChild(feld);
    await fireEvent.keyDown(feld, { key: "Backspace" });
    await fireEvent.keyDown(feld, { key: "Backspace" });
    feld.remove();
    expect(api.davDeleteItem).not.toHaveBeenCalled();
  });
});
