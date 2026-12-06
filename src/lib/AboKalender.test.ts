// Abonnierte Kalender (iCal-Adresse): anlegen, Anzeige ohne Geheimnis im
// Pfad, Takt, nur lesbar im Terminbereich.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const SECRET = "s3cr3t-" + Math.random().toString(36).slice(2);
const abo = {
  id: "abo1", name: "Intern", url: `https://kalender.example.org/ical/${SECRET}/intern.ics`, username: "",
  lastSync: 1_796_460_000, syncMinutes: 60, local: false, subscription: true,
};
const sammlungen = [
  { id: 7, accountId: "abo1", kind: "calendar", name: "Intern", color: null, enabled: true, count: 12, local: false, readonly: true },
  { id: 8, accountId: "d", kind: "calendar", name: "Arbeit", color: null, enabled: true, count: 3, local: false, readonly: false },
];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [abo]),
    davListCollections: vi.fn(async () => sammlungen),
    davSubscribe: vi.fn(async () => ({ account: abo, events: 12, skipped: 1 })),
    davSync: vi.fn(async () => ({ collections: 1, changed: 12, removed: 2, sent: 0, conflicts: 0 })),
    davSetSyncInterval: vi.fn(async () => {}),
    davLocalGet: vi.fn(async () => false),
    listAccounts: vi.fn(async () => [{ id: "m1", name: "Alice", email: "alice@example.org" }]),
    inviteCalendarGet: vi.fn(async () => null),
    notifyPreferencesGet: vi.fn(async () => null),
    davItem: vi.fn(async () => ({
      kind: "event", id: 50, collectionId: 7,
      server: { summary: "Jour fixe", location: "", description: "", allDay: false, start: 1_796_630_400, end: 1_796_632_200, startDate: null, endDate: null, recurring: true },
      mine: null, pending: null, pendingError: null,
    })),
  };
});

import * as api from "./api";
import DavAccounts from "./DavAccounts.svelte";
import EventPanel from "./EventPanel.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Abonnierte Kalender", () => {
  it("abonnieren mit Adresse und Takt", async () => {
    render(DavAccounts);
    await fireEvent.click(await screen.findByRole("button", { name: "Kalender abonnieren" }));
    await fireEvent.input(screen.getByTestId("abo-name"), { target: { value: "Intern" } });
    await fireEvent.input(screen.getByTestId("abo-url"), { target: { value: "webcal://kalender.example.org/intern.ics" } });
    await fireEvent.change(screen.getByTestId("abo-takt-neu"), { target: { value: "360" } });
    await fireEvent.click(screen.getByRole("button", { name: "Laden und abonnieren" }));
    await waitFor(() => expect(api.davSubscribe).toHaveBeenCalledWith("Intern", "webcal://kalender.example.org/intern.ics", 360));
    expect((await screen.findByRole("status")).textContent).toContain("12 Termine übernommen");
  });

  it("Abo-Knopf trägt das Globus-Symbol, nicht das Abgleich-Symbol (Issue #93)", async () => {
    render(DavAccounts);
    const knopf = await screen.findByTestId("abo-neu");
    const pfad = knopf.querySelector("path")?.getAttribute("d") ?? "";
    expect(pfad).toContain("M3 10h14");
    expect(pfad).not.toContain("M16 9a6 6 0 0 0-11-2.5");
  });

  it("Details zeigen nur den Server, nicht den geheimen Pfad; Abo-Takte", async () => {
    render(DavAccounts);
    expect(await screen.findByText("Abonnierter Kalender (nur lesbar)")).toBeTruthy();
    expect(screen.getByText("kalender.example.org")).toBeTruthy();
    expect(document.body.textContent).not.toContain(SECRET);
    const takt = screen.getByTestId("abo-takt") as HTMLSelectElement;
    expect([...takt.options].map((o) => o.value)).toEqual(["15", "30", "60", "180", "360", "1440"]);
    await fireEvent.change(takt, { target: { value: "1440" } });
    expect(api.davSetSyncInterval).toHaveBeenCalledWith("abo1", 1440);
    await fireEvent.click(screen.getByTestId("abo-aktualisieren"));
    expect((await screen.findByRole("status")).textContent).toContain("Aktualisiert: 12 Termine, 2 entfernt");
    // Abos sind kein Ziel für Einladungen.
    const ziel = screen.getByTestId("einladung-kalender") as HTMLSelectElement;
    expect([...ziel.options].map((o) => o.textContent)).not.toContain("Intern");
  });

  it("Termin aus dem Abo: ansehen ja, bearbeiten und löschen nein", async () => {
    render(EventPanel, { itemId: 50, day: null, calendars: sammlungen as api.DavCollection[], onclose: () => {}, onchanged: () => {} });
    expect(await screen.findByTestId("abo-hinweis")).toBeTruthy();
    expect(screen.queryByTestId("termin-bearbeiten")).toBeNull();
    expect(screen.queryByTestId("termin-loeschen")).toBeNull();
  });

  it("neuer Termin landet nie im Abo", async () => {
    const nurAbo = [sammlungen[0]!] as api.DavCollection[];
    vi.mocked(api.davItem).mockClear();
    render(EventPanel, { itemId: null, day: new Date(2026, 11, 7), calendars: nurAbo, onclose: () => {}, onchanged: () => {} });
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Test" } });
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    expect((await screen.findByRole("alert")).textContent).toContain("Kein beschreibbarer Kalender");
  });
});
