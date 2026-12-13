// #159: Einen einzelnen Termin einer Serie löschen, ohne die Serie zu
// löschen (Wahl „Nur diesen Termin“ / „Ganze Serie“ wie beim Bearbeiten).
// Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);

type Occ = {
  itemId: number; collectionId: number; title: string; location: string; start: number; end: number;
  allDay: boolean; recurring: boolean; partial: boolean; conflict: boolean;
};
const anfang = (): Occ[] => [
  { itemId: 7, collectionId: 1, title: "Abstimmung", location: "", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
  { itemId: 8, collectionId: 1, title: "Stand-up", location: "", start: at(7, 9), end: at(7, 9, 15), allDay: false, recurring: true, partial: false, conflict: false },
  { itemId: 8, collectionId: 1, title: "Stand-up", location: "", start: at(14, 9), end: at(14, 9, 15), allDay: false, recurring: true, partial: false, conflict: false },
  { itemId: 9, collectionId: 1, title: "Monatsrunde", location: "", start: at(10, 14), end: at(10, 15), allDay: false, recurring: true, partial: true, conflict: false },
];
let termine = anfang();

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
      server: {
        summary: id === 9 ? "Monatsrunde" : id === 8 ? "Stand-up" : "Abstimmung", location: "", description: "", allDay: false,
        start: at(7, 9), end: at(7, 9, 15), startDate: null, endDate: null, recurring: id !== 7,
        recurrence: id === 7 ? undefined : { rule: { freq: "weekly", interval: 1, end: { kind: "never" } }, exceptions: false },
      },
    })),
    davDeleteOccurrence: vi.fn(async (id: number, start: number) => {
      termine = termine.filter((t) => !(t.itemId === id && t.start === start));
      return "sent";
    }),
    davDeleteItem: vi.fn(async (id: number) => {
      termine = termine.filter((t) => t.itemId !== id);
      return "sent";
    }),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";

const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => {
  termine = anfang();
  vi.clearAllMocks();
});
afterEach(cleanup);

/** Klickt das Vorkommen mit diesem Beginn an. */
async function oeffne(itemId: number, start: number) {
  render(Calendar, { onmode: () => {}, now });
  await screen.findByText("Abstimmung");
  const el = document.querySelector<HTMLElement>(`[data-item="${itemId}"][data-start="${start}"]`)!;
  await fireEvent.click(el);
  await screen.findByTestId("termin-loeschen");
}

describe("Termin einer Serie löschen", () => {
  it("Wahl erscheint; „Nur diesen Termin“ löscht nur das Vorkommen", async () => {
    await oeffne(8, at(7, 9));
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    const frage = await screen.findByTestId("serie-loeschen-frage");
    expect(within(frage).getByText("Wiederkehrenden Termin löschen")).toBeTruthy();
    expect(screen.getByTestId("termin-loeschen").getAttribute("aria-expanded")).toBe("true");
    const nur = within(frage).getByTestId("nur-diesen-loeschen");
    expect(nur.textContent).toContain("Nur diesen Termin löschen");
    expect(nur.textContent).toContain("7. Dezember");
    await waitFor(() => expect(document.activeElement).toBe(nur));
    expect(api.davDeleteOccurrence).not.toHaveBeenCalled();
    await fireEvent.click(nur);
    await waitFor(() => expect(api.davDeleteOccurrence).toHaveBeenCalledWith(8, at(7, 9), api.localZone()));
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    // Danach ist der zeitlich nächste Termin gewählt: der 10.12. (Monatsrunde).
    await waitFor(() => expect(document.activeElement?.getAttribute("data-start")).toBe(String(at(10, 14))));
    // Das übrige Vorkommen der Serie bleibt.
    expect(document.querySelector(`[data-item="8"][data-start="${at(14, 9)}"]`)).toBeTruthy();
    expect(document.querySelector(`[data-item="8"][data-start="${at(7, 9)}"]`)).toBeNull();
  });

  it("„Ganze Serie löschen“ löscht alle Vorkommen", async () => {
    await oeffne(8, at(14, 9));
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    await fireEvent.click(await screen.findByTestId("serie-loeschen"));
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(8));
    expect(api.davDeleteOccurrence).not.toHaveBeenCalled();
    await waitFor(() => expect(document.querySelector('[data-item="8"]')).toBeNull());
  });

  it("Entf öffnet die Wahl, ein zweites Entf löscht nichts, Escape bricht ab", async () => {
    await oeffne(8, at(7, 9));
    await fireEvent.keyDown(window, { key: "Delete" });
    const nur = await screen.findByTestId("nur-diesen-loeschen");
    await waitFor(() => expect(document.activeElement).toBe(nur));
    await fireEvent.keyDown(window, { key: "Delete" });
    expect(api.davDeleteOccurrence).not.toHaveBeenCalled();
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    await fireEvent.keyDown(nur, { key: "Escape" });
    expect(screen.queryByTestId("serie-loeschen-frage")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("termin-loeschen")));
  });

  it("Teilweise berechnete Wiederholung: nur die ganze Serie", async () => {
    await oeffne(9, at(10, 14));
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    const frage = await screen.findByTestId("serie-loeschen-frage");
    expect(within(frage).queryByTestId("nur-diesen-loeschen")).toBeNull();
    expect(within(frage).getByTestId("serie-loeschen")).toBeTruthy();
    expect(frage.textContent).toContain("nur mit der ganzen Serie");
  });

  it("Fehler des Kerns: Meldung, nichts entfernt", async () => {
    vi.mocked(api.davDeleteOccurrence).mockRejectedValueOnce("Nicht gefunden.");
    await oeffne(8, at(7, 9));
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    await fireEvent.click(await screen.findByTestId("nur-diesen-loeschen"));
    expect((await screen.findByText("Nicht gefunden.")).getAttribute("role")).toBe("alert");
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    expect(document.querySelector(`[data-item="8"][data-start="${at(7, 9)}"]`)).toBeTruthy();
  });

  it("einmaliger Termin: wie bisher zweimal Papierkorb, keine Wahl", async () => {
    await oeffne(7, at(4, 9));
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    expect(screen.queryByTestId("serie-loeschen-frage")).toBeNull();
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(7));
    expect(api.davDeleteOccurrence).not.toHaveBeenCalled();
  });
});
