// Kalender: Termin per Klick auf eine Uhrzeit, Ziehen eines Zeitraums oder
// Klick auf einen Tag anlegen (Issue #77). Nur beschreibbare Kalender.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);
const HOUR = 44; // Höhe einer Stunde im Raster (Calendar.svelte)

let sammlungen: Record<string, unknown>[] = [];
const mitAbo = [
  { id: 3, accountId: "d1", kind: "calendar", name: "Feiertage (Abo)", color: "#888888", enabled: true, readonly: true, count: 0 },
  { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 1 },
];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => sammlungen),
    davEvents: vi.fn(async () => [
      { itemId: 7, collectionId: 1, title: "Abstimmung", location: "", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
    ]),
    davItem: vi.fn(async (id: number) => ({
      kind: "event", id, collectionId: 1, mine: null,
      server: { summary: "Abstimmung", location: "", description: "", allDay: false, start: at(4, 9), end: at(4, 10), startDate: null, endDate: null, recurring: false },
    })),
    davSaveEvent: vi.fn(async () => ({ id: 11, outcome: "sent" })),
    davSetCollectionEnabled: vi.fn(async () => {}),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";

// Freitag, 4. Dezember 2026, 8:00 Uhr.
const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => {
  sammlungen = mitAbo;
  vi.mocked(api.davSaveEvent).mockClear();
});
afterEach(cleanup);

const zeige = (el: Element | Window, type: string, y: number) =>
  fireEvent(el, new PointerEvent(type, { bubbles: true, clientX: 20, clientY: y, button: 0 }));

/** Spalte im Stundenraster; jsdom liefert für getBoundingClientRect 0, also
 *  entspricht clientY der Position im Raster. */
async function spalte(view: "Woche" | "Tag", index: number) {
  render(Calendar, { onmode: () => {}, now });
  await screen.findByText("Abstimmung");
  await fireEvent.click(screen.getByRole("radio", { name: view }));
  return screen.getAllByTestId("stunden")[index]!;
}

const feld = (id: string) => (screen.getByTestId(id) as HTMLInputElement).value;

describe("Termin im Stundenraster anlegen", () => {
  it("Klick auf eine Uhrzeit: eine Stunde ab der (auf 15 min abgerundeten) Position", async () => {
    const fr = await spalte("Woche", 4);
    await zeige(fr, "pointerdown", 10 * HOUR + (20 / 60) * HOUR);
    await zeige(window, "pointerup", 10 * HOUR + (20 / 60) * HOUR);
    expect(feld("beginn-datum")).toBe("2026-12-04");
    expect(feld("beginn-zeit")).toBe("10:15");
    expect(feld("ende-datum")).toBe("2026-12-04");
    expect(feld("ende-zeit")).toBe("11:15");
  });

  it("Ziehen von 10 bis 12 Uhr legt genau diesen Zeitraum an und speichert ihn", async () => {
    const fr = await spalte("Woche", 4);
    await zeige(fr, "pointerdown", 10 * HOUR);
    await zeige(window, "pointermove", 11 * HOUR);
    await zeige(window, "pointermove", 12 * HOUR);
    expect(screen.getByTestId("zeitraum").textContent).toContain("10:00 – 12:00");
    await zeige(window, "pointerup", 12 * HOUR);
    expect(screen.queryByTestId("zeitraum")).toBeNull();
    expect(feld("beginn-zeit")).toBe("10:00");
    expect(feld("ende-zeit")).toBe("12:00");
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Workshop" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const [coll, id, ev] = vi.mocked(api.davSaveEvent).mock.calls[0]!;
    expect(coll).toBe(1); // beschreibbarer Kalender, nicht das Abo
    expect(id).toBeNull();
    expect(ev).toMatchObject({ summary: "Workshop", allDay: false, start: at(4, 10), end: at(4, 12) });
  });

  it("Ziehen nach oben und in der Tagesansicht", async () => {
    const tag = await spalte("Tag", 0);
    expect(screen.getAllByTestId("stunden")).toHaveLength(1);
    await zeige(tag, "pointerdown", 16 * HOUR);
    await zeige(window, "pointermove", 14.5 * HOUR);
    await zeige(window, "pointerup", 14.5 * HOUR);
    expect(feld("beginn-datum")).toBe("2026-12-04");
    expect(feld("beginn-zeit")).toBe("14:30");
    expect(feld("ende-zeit")).toBe("16:00");
  });

  it("kleine Bewegung bleibt Klick; Esc bricht ab; vorhandener Termin wird geöffnet statt angelegt", async () => {
    const fr = await spalte("Woche", 4);
    // 3 px: unter der Schwelle, also Klick mit einer Stunde.
    await zeige(fr, "pointerdown", 13 * HOUR);
    await zeige(window, "pointermove", 13 * HOUR + 3);
    expect(screen.queryByTestId("zeitraum")).toBeNull();
    await zeige(window, "pointerup", 13 * HOUR + 3);
    expect(feld("beginn-zeit")).toBe("13:00");
    expect(feld("ende-zeit")).toBe("14:00");
    // Esc während des Ziehens: nichts Neues.
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    await zeige(fr, "pointerdown", 15 * HOUR);
    await zeige(window, "pointermove", 17 * HOUR);
    await fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("zeitraum")).toBeNull();
    await zeige(window, "pointerup", 17 * HOUR);
    expect(screen.queryByTestId("titel")).toBeNull();
    // Druck auf einen vorhandenen Termin legt nichts an.
    const block = screen.getAllByText("Abstimmung").map((e) => e.closest("button")).find((b) => b?.classList.contains("block"))!;
    await zeige(block, "pointerdown", 9 * HOUR);
    await zeige(window, "pointerup", 9 * HOUR);
    expect(screen.queryByTestId("titel")).toBeNull();
  });

  it("Kalenderwahl zeigt nur beschreibbare Kalender", async () => {
    const fr = await spalte("Woche", 4);
    await zeige(fr, "pointerdown", 10 * HOUR);
    await zeige(window, "pointerup", 10 * HOUR);
    const optionen = [...(screen.getByTestId("kalender-wahl") as HTMLSelectElement).options].map((o) => o.textContent);
    expect(optionen).toEqual(["Arbeit"]);
  });

  it("nur Abo-Kalender: Klick und Ziehen legen nichts an", async () => {
    sammlungen = [mitAbo[0]!];
    render(Calendar, { onmode: () => {}, now });
    await screen.findByText("Abstimmung");
    await fireEvent.click(screen.getByRole("radio", { name: "Woche" }));
    const fr = screen.getAllByTestId("stunden")[4]!;
    await zeige(fr, "pointerdown", 10 * HOUR);
    await zeige(window, "pointermove", 12 * HOUR);
    expect(screen.queryByTestId("zeitraum")).toBeNull();
    await zeige(window, "pointerup", 12 * HOUR);
    expect(screen.queryByTestId("titel")).toBeNull();
  });
});

describe("Termin in der Monatsansicht anlegen", () => {
  it("Klick auf einen Tag: nächste volle Stunde, eine Stunde lang", async () => {
    render(Calendar, { onmode: () => {}, now });
    await screen.findByText("Abstimmung");
    const tag = screen.getByRole("gridcell", { name: /^7\. 2026-12-07/ });
    await fireEvent.click(tag);
    expect(feld("beginn-datum")).toBe("2026-12-07");
    expect(feld("beginn-zeit")).toBe("09:00");
    expect(feld("ende-zeit")).toBe("10:00");
  });

  it("Klick auf einen Termin im Tag öffnet ihn, legt nichts an", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    expect(await screen.findByTestId("termin-bearbeiten")).toBeTruthy();
    expect(screen.queryByTestId("titel")).toBeNull();
  });
});
