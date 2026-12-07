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

beforeEach(() => {
  vi.mocked(api.davSaveEvent).mockClear();
  vi.mocked(api.davResolveConflict).mockClear();
});
afterEach(cleanup);

describe("Kalender", () => {
  it("zeigt den Monat mit Terminen und öffnet einen Termin", async () => {
    render(Calendar, { onmode: () => {}, now });
    expect(await screen.findByRole("heading", { name: "Dezember 2026" })).toBeTruthy();
    await fireEvent.click(await screen.findByText("Abstimmung"));
    expect(await screen.findByText("Fr, 4. Dezember 2026, 09:00–10:00")).toBeTruthy();
    expect(screen.getByText(/Raum 2/)).toBeTruthy();
  });

  // Vorgabe Andreas 2026-12-07 (#134): Serientermine sind immer bearbeitbar.
  // Bearbeiten fragt zuerst nach dem Umfang (nur dieser Termin / ganze Serie).
  it("wiederkehrende Termine fragen beim Bearbeiten nach dem Umfang", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Stand-up"));
    const edit = await screen.findByTestId("termin-bearbeiten");
    expect(edit.getAttribute("aria-disabled")).toBeNull();
    expect(screen.getByTestId("serie-hinweis").textContent).toMatch(/Wiederkehrend/);
    await fireEvent.click(edit);
    expect(await screen.findByTestId("serie-frage")).toBeTruthy();
    expect(screen.getByTestId("ganze-serie")).toBeTruthy();
    expect(screen.queryByTestId("titel")).toBeNull();
  });

  it("Konflikt zeigt beide Fassungen und lässt wählen", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Planung"));
    expect(await screen.findByText("Meine Fassung")).toBeTruthy();
    expect(screen.getAllByText("Serverfassung").length).toBeGreaterThan(0);
    await fireEvent.click(screen.getByTestId("meine-fassung"));
    expect(api.davResolveConflict).toHaveBeenCalledWith(9, true);
  });

  it("neuer Termin: Ende vor Beginn wird abgewiesen, sonst gespeichert", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByTestId("neu"));
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Neu" } });
    await fireEvent.input(screen.getByTestId("beginn-zeit"), { target: { value: "11:00" } });
    await fireEvent.input(screen.getByTestId("ende-zeit"), { target: { value: "10:00" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    expect(await screen.findByText("Das Ende liegt vor dem Beginn.")).toBeTruthy();
    expect(api.davSaveEvent).not.toHaveBeenCalled();
    await fireEvent.input(screen.getByTestId("ende-zeit"), { target: { value: "12:30" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const [coll, id, ev] = vi.mocked(api.davSaveEvent).mock.calls[0]!;
    expect(coll).toBe(1);
    expect(id).toBeNull();
    expect(ev).toMatchObject({ summary: "Neu", allDay: false, start: at(4, 11), end: at(4, 12, 30) });
  });

  it("ganztägig: Datum mit inklusivem Ende", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByTestId("neu"));
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Urlaub" } });
    await fireEvent.click(screen.getByLabelText("Ganztägig"));
    await fireEvent.input(screen.getByTestId("ende-datum"), { target: { value: "2026-12-06" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![2]).toMatchObject({
      allDay: true, startDate: "2026-12-04", endDate: "2026-12-06",
    });
  });

  it("Wochenansicht und Navigation", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByRole("radio", { name: "Woche" }));
    expect(screen.getByRole("heading", { name: "30. Nov. – 6. Dez. 2026" })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Nächste Woche" }));
    expect(screen.getByRole("heading", { name: "7. Dez. – 13. Dez. 2026" })).toBeTruthy();
    await waitFor(() => expect(api.davEvents).toHaveBeenLastCalledWith(
      Math.floor(new Date(2026, 11, 7).getTime() / 1000),
      Math.floor(new Date(2026, 11, 14).getTime() / 1000),
    ));
  });

  it("Ändern: Zusammenführung wird gemeldet", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    await fireEvent.click(await screen.findByTestId("termin-bearbeiten"));
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Neu" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    expect(await screen.findByText(/Mit Änderungen vom Server zusammengeführt/)).toBeTruthy();
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![1]).toBe(7);
  });

  it("wartende Änderung: Hinweis, Fehler und Verwerfen", async () => {
    render(Calendar, { onmode: () => {}, now });
    const chip = await screen.findByText("Offline");
    expect(chip.closest("button")!.querySelector('[aria-label="Wartet auf den Server"]')).toBeTruthy();
    await fireEvent.click(chip);
    expect(await screen.findByText(/Änderung wartet auf den Server/)).toBeTruthy();
    expect(screen.getByText(/Keine Verbindung zum Server/)).toBeTruthy();
    await fireEvent.click(screen.getByTestId("verwerfen"));
    await waitFor(() => expect(api.davDiscardPending).toHaveBeenCalledWith(10));
  });
});
