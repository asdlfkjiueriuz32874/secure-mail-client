// Feature 36: Serientermine bearbeiten (nur dieser Termin / ganze Serie),
// einmaligen Termin in eine Serie umwandeln; Einstellung Standard aus.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);

const ansicht = (o: Partial<Record<string, unknown>> = {}) => ({
  summary: "Abstimmung", location: "Raum 2", description: "", allDay: false,
  start: at(4, 9), end: at(4, 10), startDate: null, endDate: null, recurring: false, ...o,
});

let seriesOn = true;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    seriesEditGet: vi.fn(async () => seriesOn),
    seriesEditSet: vi.fn(async (on: boolean) => on),
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => [
      { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 3 },
    ]),
    davEvents: vi.fn(async () => [
      { itemId: 7, collectionId: 1, title: "Abstimmung", location: "Raum 2", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
      { itemId: 8, collectionId: 1, title: "Stand-up", location: "", start: at(7, 9), end: at(7, 9, 15), allDay: false, recurring: true, partial: false, conflict: false },
      { itemId: 8, collectionId: 1, title: "Stand-up spät", location: "Raum 5", start: at(14, 11), end: at(14, 11, 30), allDay: false, recurring: true, partial: false, conflict: false },
      { itemId: 9, collectionId: 1, title: "Monatsrunde", location: "", start: at(10, 14), end: at(10, 15), allDay: false, recurring: true, partial: true, conflict: false },
    ]),
    davItem: vi.fn(async (id: number) => {
      if (id === 8)
        return {
          kind: "event", id, collectionId: 1, mine: null,
          server: ansicht({
            summary: "Stand-up", location: "", start: at(7, 9), end: at(7, 9, 15), recurring: true,
            recurrence: { rule: { freq: "weekly", interval: 1, end: { kind: "count", count: 10 } }, exceptions: true },
          }),
        };
      if (id === 9)
        return {
          kind: "event", id, collectionId: 1, mine: null,
          server: ansicht({ summary: "Monatsrunde", start: at(10, 14), end: at(10, 15), recurring: true, recurrence: { rule: null, exceptions: false } }),
        };
      return { kind: "event", id, collectionId: 1, server: ansicht(), mine: null };
    }),
    davSaveEvent: vi.fn(async () => ({ id: 8, outcome: "sent" })),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";
import SeriesSettings from "./SeriesSettings.svelte";

const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => {
  seriesOn = true;
  vi.mocked(api.davSaveEvent).mockClear();
  vi.mocked(api.seriesEditSet).mockClear();
});
afterEach(cleanup);

async function openEdit(title: string) {
  render(Calendar, { onmode: () => {}, now });
  await fireEvent.click(await screen.findByText(title));
  const edit = await screen.findByTestId("termin-bearbeiten");
  await waitFor(() => expect(edit.getAttribute("aria-disabled")).toBeNull());
  await fireEvent.click(edit);
}

const saved = () => vi.mocked(api.davSaveEvent).mock.calls[0]!;

describe("Serientermine", () => {
  it("Standard aus: nur lesbar, keine Frage, kein Speichern", async () => {
    seriesOn = false;
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Stand-up"));
    expect(await screen.findByText(/nur lesbar/)).toBeTruthy();
    const edit = screen.getByTestId("termin-bearbeiten");
    expect(edit.getAttribute("aria-disabled")).toBe("true");
    await fireEvent.click(edit);
    expect(screen.queryByTestId("serie-frage")).toBeNull();
    expect(screen.queryByTestId("titel")).toBeNull();
    expect(api.davSaveEvent).not.toHaveBeenCalled();
  });

  it("zeigt die Wiederholung an", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Stand-up"));
    expect(await screen.findByText(/Wiederkehrend – wöchentlich, 10 Termine/)).toBeTruthy();
  });

  it("nur dieser Termin: Ausnahme mit Beginn des Vorkommens, ohne Teilnehmer und Regel", async () => {
    await openEdit("Stand-up spät");
    const frage = await screen.findByTestId("serie-frage");
    expect(frage.getAttribute("role")).toBe("group");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("nur-dieser")));
    await fireEvent.click(screen.getByTestId("nur-dieser"));
    // Werte des angeklickten (verschobenen) Vorkommens.
    expect((screen.getByTestId("titel") as HTMLInputElement).value).toBe("Stand-up spät");
    expect((screen.getByTestId("beginn-zeit") as HTMLInputElement).value).toBe("11:00");
    expect(screen.queryByTestId("wiederholung")).toBeNull();
    // Erinnerung gilt für die ganze Serie: beim Einzeltermin nicht wählbar.
    expect(screen.queryByTestId("erinnerung")).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Teilnehmer" })).toBeNull();
    expect((screen.getByLabelText(/Ganztägig/) as HTMLInputElement).disabled).toBe(true);
    await fireEvent.input(screen.getByTestId("beginn-zeit"), { target: { value: "12:00" } });
    await fireEvent.input(screen.getByTestId("ende-zeit"), { target: { value: "12:30" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const [coll, id, ev] = saved();
    expect([coll, id]).toEqual([1, 8]);
    expect(ev.scope).toEqual({ kind: "occurrence", start: at(14, 11) });
    expect(ev.start).toBe(at(14, 12));
    expect(ev.recurrence).toBeUndefined();
    expect(ev.attendees).toBeUndefined();
    expect(ev.alarm).toBeUndefined();
    expect(typeof ev.tz).toBe("string");
  });

  it("ganze Serie: Wiederholung ändern und entfernen", async () => {
    await openEdit("Stand-up");
    await fireEvent.click(await screen.findByTestId("ganze-serie"));
    expect(screen.getByRole("heading", { name: "Serie bearbeiten" })).toBeTruthy();
    expect((screen.getByTestId("wiederholung-art") as HTMLSelectElement).value).toBe("weekly");
    // Nur Titel geändert: Wiederholung bleibt unverändert (nicht gesendet).
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Daily" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(saved()[2].scope).toEqual({ kind: "series" });
    expect(saved()[2].recurrence).toBeUndefined();
    cleanup();
    vi.mocked(api.davSaveEvent).mockClear();

    await openEdit("Stand-up");
    await fireEvent.click(await screen.findByTestId("ganze-serie"));
    await fireEvent.change(screen.getByTestId("wiederholung-art"), { target: { value: "" } });
    expect(screen.getByTestId("ausnahmen-hinweis")).toBeTruthy();
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(saved()[2].recurrence).toEqual({ kind: "none" });
  });

  it("einmaligen Termin in eine Serie umwandeln", async () => {
    await openEdit("Abstimmung");
    expect(screen.queryByTestId("serie-frage")).toBeNull();
    await fireEvent.change(screen.getByTestId("wiederholung-art"), { target: { value: "weekly" } });
    await fireEvent.input(screen.getByTestId("wiederholung-intervall"), { target: { value: "2" } });
    await fireEvent.change(screen.getByTestId("wiederholung-ende"), { target: { value: "count" } });
    await fireEvent.input(screen.getByTestId("wiederholung-anzahl"), { target: { value: "3" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const ev = saved()[2];
    expect(ev.scope).toBeUndefined();
    expect(ev.recurrence).toEqual({ kind: "set", rule: { freq: "weekly", interval: 2, end: { kind: "count", count: 3 } } });
  });

  it("ungültige Wiederholung wird nicht gespeichert", async () => {
    await openEdit("Abstimmung");
    await fireEvent.change(screen.getByTestId("wiederholung-art"), { target: { value: "daily" } });
    await fireEvent.input(screen.getByTestId("wiederholung-intervall"), { target: { value: "0" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    expect(await screen.findByText(/Intervall 1 bis 99/)).toBeTruthy();
    await fireEvent.input(screen.getByTestId("wiederholung-intervall"), { target: { value: "1" } });
    await fireEvent.change(screen.getByTestId("wiederholung-ende"), { target: { value: "until" } });
    await fireEvent.input(screen.getByTestId("wiederholung-bis"), { target: { value: "2026-12-01" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    expect(await screen.findByText(/vor dem Beginn/)).toBeTruthy();
    expect(api.davSaveEvent).not.toHaveBeenCalled();
  });

  it("fremde Regel: nur ganze Serie, Regel bleibt unverändert", async () => {
    await openEdit("Monatsrunde");
    await screen.findByTestId("serie-frage");
    expect(screen.queryByTestId("nur-dieser")).toBeNull();
    expect(screen.getByText(/nur als ganze Serie/)).toBeTruthy();
    await fireEvent.click(screen.getByTestId("ganze-serie"));
    expect((screen.getByTestId("wiederholung-art") as HTMLSelectElement).value).toBe("custom");
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(saved()[2].recurrence).toBeUndefined();
    expect(saved()[2].scope).toEqual({ kind: "series" });
  });

  it("Esc schließt die Frage ohne Änderung", async () => {
    await openEdit("Stand-up");
    const btn = await screen.findByTestId("ganze-serie");
    await fireEvent.keyDown(btn, { key: "Escape" });
    expect(screen.queryByTestId("serie-frage")).toBeNull();
    expect(screen.queryByTestId("titel")).toBeNull();
  });

  it("Einstellung schaltet um", async () => {
    seriesOn = false;
    render(SeriesSettings);
    const box = (await screen.findByTestId("serien-bearbeiten")) as HTMLInputElement;
    await waitFor(() => expect(box.checked).toBe(false));
    await fireEvent.click(box);
    await waitFor(() => expect(api.seriesEditSet).toHaveBeenCalledWith(true));
    expect(box.checked).toBe(true);
  });
});
