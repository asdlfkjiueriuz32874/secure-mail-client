// Termine mit Teilnehmern (Issue #83): erfassen, Konto für Einladungen,
// Anzeige mit Status, nur der Organisator ändert Teilnehmer.
// Nur synthetische Adressen (example.org).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type * as apiTypes from "./api";

const at = (d: number, h: number) => Math.floor(new Date(2027, 0, d, h).getTime() / 1000);
let server: Record<string, unknown> = {};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [
      { id: "a1", name: "Alice Privat", email: "alice@example.org" },
      { id: "a2", name: "Alice Arbeit", email: "alice.arbeit@example.org" },
    ]),
    inviteCalendarGet: vi.fn(async (id: string) => (id === "a2" ? 1 : null)),
    davItem: vi.fn(async (id: number) => ({ kind: "event", id, collectionId: 1, server, mine: null })),
    davSaveEvent: vi.fn(async () => ({ id: 5, outcome: "sent" })),
    davDeleteItem: vi.fn(async () => "sent"),
    suggestAddresses: vi.fn(async () => []),
  };
});

import * as api from "./api";
import EventPanel from "./EventPanel.svelte";

const kalender = [
  { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 1 },
] as apiTypes.DavCollection[];

const basis = {
  summary: "Planung", location: "", description: "", allDay: false,
  start: at(15, 10), end: at(15, 11), startDate: null, endDate: null, recurring: false,
};

beforeEach(() => {
  vi.mocked(api.davSaveEvent).mockClear();
  server = { ...basis };
});
afterEach(cleanup);

const panel = (itemId: number | null) =>
  render(EventPanel, { itemId, day: new Date(2027, 0, 15), calendars: kalender, onclose: () => {}, onchanged: () => {} });

describe("Teilnehmer", () => {
  it("neuer Termin: Teilnehmer und Konto aus der Kalenderzuordnung gehen an den Kern", async () => {
    panel(null);
    await fireEvent.input(screen.getByTestId("titel"), { target: { value: "Workshop" } });
    await fireEvent.input(screen.getByRole("combobox", { name: "Teilnehmer" }), {
      target: { value: "bob@example.org, Carl Beispiel <Carl@example.org>" },
    });
    expect(screen.getByTestId("einladung-hinweis").textContent).toContain("Einladung per E-Mail");
    // Zwei Konten: Auswahl sichtbar, Vorgabe ist das dem Kalender zugeordnete.
    const wahl = (await screen.findByTestId("einladen-als")) as HTMLSelectElement;
    await waitFor(() => expect(wahl.value).toBe("a2"));
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const [coll, id, ev] = vi.mocked(api.davSaveEvent).mock.calls[0]!;
    expect([coll, id]).toEqual([1, null]);
    expect(ev).toMatchObject({ attendees: ["bob@example.org", "carl@example.org"], organizerAccount: "a2" });
    expect(await screen.findByText(/Einladungen und Absagen liegen im Postausgang/)).toBeTruthy();
  });

  it("Anzeige mit Status und Herkunft der Antwort", async () => {
    server = {
      ...basis,
      organizer: { email: "alice@example.org", name: "Alice", status: "needs-action" },
      attendees: [
        { email: "bob@example.org", name: "Bob", status: "accepted", via: "signed" },
        { email: "carl@example.org", name: "", status: "tentative", via: "unsigned" },
        { email: "dora@example.org", name: "", status: "declined" },
        { email: "eve@example.org", name: "", status: "needs-action" },
      ],
    };
    panel(7);
    const liste = await screen.findByTestId("teilnehmer-liste");
    const st = [...liste.querySelectorAll("[data-testid=teilnehmer-status]")].map((e) => e.textContent);
    expect(st).toEqual(["Zugesagt", "Vielleicht", "Abgesagt", "Offen"]);
    expect(liste.textContent).toContain("signierte Antwort");
    expect(liste.textContent).toContain("Antwort nicht signiert");
    expect(liste.textContent).toContain("Organisator: Alice");
  });

  it("eigener Termin: Teilnehmer entfernen kündigt die Absage an und speichert die neue Liste", async () => {
    server = {
      ...basis,
      organizer: { email: "alice@example.org", name: "Alice", status: "needs-action" },
      attendees: [
        { email: "bob@example.org", name: "Bob", status: "accepted" },
        { email: "carl@example.org", name: "", status: "needs-action" },
      ],
    };
    panel(7);
    await screen.findByTestId("teilnehmer-liste");
    await waitFor(() => expect(api.listAccounts).toHaveBeenCalled());
    await fireEvent.click(screen.getByTestId("termin-bearbeiten"));
    // Vorhandene Teilnehmer als Chips; Carl entfernen.
    const chips = [...document.querySelectorAll("[data-testid=teilnehmer-chips] .chip span")].map((e) => e.textContent);
    expect(chips).toEqual(["bob@example.org", "carl@example.org"]);
    await fireEvent.click(screen.getByRole("button", { name: "Empfänger carl@example.org entfernen" }));
    expect(screen.getByTestId("einladung-hinweis").textContent).toContain("Entfernte Teilnehmer erhalten eine Absage");
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    const ev = vi.mocked(api.davSaveEvent).mock.calls[0]![2];
    expect(ev.attendees).toEqual(["bob@example.org"]);
    expect(ev.organizerAccount).toBeNull();
  });

  it("fremder Organisator: Teilnehmer nicht änderbar, Liste wird nicht mitgeschickt", async () => {
    server = {
      ...basis,
      organizer: { email: "mallory@example.org", name: "", status: "needs-action" },
      attendees: [{ email: "alice@example.org", name: "", status: "accepted" }],
    };
    panel(7);
    await screen.findByTestId("teilnehmer-liste");
    await waitFor(() => expect(api.listAccounts).toHaveBeenCalled());
    await fireEvent.click(screen.getByTestId("termin-bearbeiten"));
    expect(screen.queryByRole("combobox", { name: "Teilnehmer" })).toBeNull();
    expect(screen.getByText("Teilnehmer ändert nur der Organisator.")).toBeTruthy();
    await fireEvent.submit(screen.getByTestId("titel").closest("form")!);
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![2]).not.toHaveProperty("attendees");
  });

  it("Löschen eines eigenen Termins kündigt die Absage an", async () => {
    server = {
      ...basis,
      organizer: { email: "alice@example.org", name: "Alice", status: "needs-action" },
      attendees: [{ email: "bob@example.org", name: "Bob", status: "accepted" }],
    };
    panel(7);
    await screen.findByTestId("teilnehmer-liste");
    await waitFor(() => expect(api.listAccounts).toHaveBeenCalled());
    await fireEvent.click(screen.getByTestId("termin-loeschen"));
    expect(screen.getByRole("status").textContent).toContain("Alle Teilnehmer erhalten eine Absage");
  });
});
