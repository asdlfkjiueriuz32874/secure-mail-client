// #171: Arbeitszeit im Kalender, Kontextmenü-Breite, Reagieren in der
// Werkzeugleiste, Label-Menü schließt bei Nachrichtenwechsel. Nur
// synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkHours } from "./api";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);
let arbeitszeit: WorkHours = { enabled: true, start: 8 * 60, end: 17 * 60, days: [1, 2, 3, 4, 5] };

const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false, forwarded: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false, labels: [] as string[],
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    workHoursGet: vi.fn(async () => arbeitszeit),
    workHoursSet: vi.fn(async (h: WorkHours) => h),
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => [{ id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 1 }]),
    davEvents: vi.fn(async () => [
      { itemId: 7, collectionId: 1, title: "Abstimmung", location: "", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
    ]),
    onDavSync: vi.fn(async () => () => {}),
    // Mailbox
    listAccounts: vi.fn(async () => [
      { id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" },
    ]),
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 2, unread: 0 },
    ]),
    listMessages: vi.fn(async () => [zeile(10, "Angebot"), zeile(11, "Rechnung")]),
    readMessage: vi.fn(async (_a: string, id: number) => ({
      state: "ok",
      view: { subject: id === 10 ? "Angebot" : "Rechnung", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
    messageReactions: vi.fn(async (_a: string, id: number) => ({
      allowed: id === 10,
      items: id === 10 ? [{ emoji: "🎉", from: "alice@example.org", own: true, pending: false, date: 1 }] : [],
    })),
    reactToMessage: vi.fn(async () => 1),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    markSeen: vi.fn(async () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    labelsList: vi.fn(async () => [{ name: "Wichtig", keyword: "Wichtig" }]),
    setMessageLabel: vi.fn(async () => 1),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";
import Mailbox from "./Mailbox.svelte";
import WorkHoursSettings from "./WorkHoursSettings.svelte";
import { fromTime, isWorkDay, offRanges, toTime } from "./workHours.svelte";

const now = () => new Date(2026, 11, 4, 8, 0); // Freitag

beforeEach(() => {
  arbeitszeit = { enabled: true, start: 8 * 60, end: 17 * 60, days: [1, 2, 3, 4, 5] };
  vi.clearAllMocks();
});
afterEach(cleanup);

describe("Arbeitszeit: Berechnung", () => {
  const wh: WorkHours = { enabled: true, start: 480, end: 1020, days: [1, 2, 3, 4, 5] };
  it("Arbeitstag: vor Beginn und nach Ende dunkler; freier Tag ganz", () => {
    expect(offRanges(new Date(2026, 11, 4), wh)).toEqual([[0, 480], [1020, 1440]]); // Freitag
    expect(offRanges(new Date(2026, 11, 5), wh)).toEqual([[0, 1440]]); // Samstag
    expect(offRanges(new Date(2026, 11, 6), wh)).toEqual([[0, 1440]]); // Sonntag
    expect(offRanges(new Date(2026, 11, 4), { ...wh, start: 0, end: 1440 })).toEqual([]);
    expect(offRanges(new Date(2026, 11, 5), { ...wh, enabled: false })).toEqual([]);
    expect(isWorkDay(new Date(2026, 11, 7), wh)).toBe(true); // Montag
    expect(isWorkDay(new Date(2026, 11, 6), wh)).toBe(false);
    expect(isWorkDay(new Date(2026, 11, 6), { ...wh, enabled: false })).toBe(true);
  });
  it("Uhrzeiten lesen und schreiben, Unsinn abweisen", () => {
    expect(toTime(480)).toBe("08:00");
    expect(toTime(1440)).toBe("24:00");
    expect(fromTime("17:30")).toBe(1050);
    expect(fromTime("24:00")).toBe(1440);
    for (const bad of ["", "8", "25:00", "24:01", "12:60", "ab:cd", "08:00; x"]) expect(fromTime(bad), bad).toBeNull();
  });
});

describe("Arbeitszeit im Kalender", () => {
  it("Woche: Arbeitstage zweimal, freie Tage ganz abgedunkelt", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByRole("radio", { name: "Woche" }));
    await waitFor(() => expect(screen.getAllByTestId("ausserhalb-arbeitszeit")).toHaveLength(5 * 2 + 2));
    const cols = screen.getAllByTestId("stunden");
    expect(cols).toHaveLength(7);
    const fr = within(cols[4]!).getAllByTestId("ausserhalb-arbeitszeit");
    expect(fr.map((b) => [b.style.top, b.style.height])).toEqual([
      ["0px", `${8 * 44}px`],
      [`${17 * 44}px`, `${7 * 44}px`],
    ]);
    const sa = within(cols[5]!).getAllByTestId("ausserhalb-arbeitszeit");
    expect(sa.map((b) => b.style.height)).toEqual([`${24 * 44}px`]);
    expect(sa[0]!.getAttribute("aria-hidden")).toBe("true");
  });

  it("Monat: arbeitsfreie Tage dunkler; ausgeschaltet nichts", async () => {
    render(Calendar, { onmode: () => {}, now });
    const sa = await screen.findByRole("gridcell", { name: /^5\. 2026-12-05/ });
    await waitFor(() => expect(sa.classList.contains("off")).toBe(true));
    expect(screen.getByRole("gridcell", { name: /^4\. 2026-12-04/ }).classList.contains("off")).toBe(false);
    cleanup();
    arbeitszeit = { ...arbeitszeit, enabled: false };
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByRole("radio", { name: "Woche" }));
    await waitFor(() => expect(api.workHoursGet).toHaveBeenCalled());
    expect(screen.queryAllByTestId("ausserhalb-arbeitszeit")).toHaveLength(0);
  });
});

describe("Einstellung Arbeitszeit", () => {
  it("lädt, speichert Beginn/Ende und Arbeitstage", async () => {
    render(WorkHoursSettings);
    const beginn = (await screen.findByTestId("arbeitszeit-beginn")) as HTMLInputElement;
    await waitFor(() => expect(beginn.disabled).toBe(false));
    expect(beginn.value).toBe("08:00");
    expect((screen.getByTestId("arbeitszeit-ende") as HTMLInputElement).value).toBe("17:00");
    expect((screen.getByRole("checkbox", { name: "Samstag" }) as HTMLInputElement).checked).toBe(false);
    await fireEvent.input(beginn, { target: { value: "07:30" } });
    await fireEvent.change(beginn);
    await waitFor(() => expect(api.workHoursSet).toHaveBeenLastCalledWith({ enabled: true, start: 450, end: 1020, days: [1, 2, 3, 4, 5] }));
    await fireEvent.click(screen.getByRole("checkbox", { name: "Samstag" }));
    await waitFor(() => expect(api.workHoursSet).toHaveBeenLastCalledWith({ enabled: true, start: 450, end: 1020, days: [1, 2, 3, 4, 5, 6] }));
  });

  it("Beginn nach Ende: Fehler, nichts gespeichert", async () => {
    render(WorkHoursSettings);
    const ende = (await screen.findByTestId("arbeitszeit-ende")) as HTMLInputElement;
    await waitFor(() => expect(ende.disabled).toBe(false));
    await fireEvent.input(ende, { target: { value: "07:00" } });
    await fireEvent.change(ende);
    expect((await screen.findByRole("alert")).textContent).toContain("Beginn muss vor dem Ende");
    expect(api.workHoursSet).not.toHaveBeenCalled();
  });
});

describe("Werkzeugleiste und Menüs", () => {
  async function oeffne(subject: string) {
    const row = (await screen.findByText(subject, { selector: ".subj-text" })).closest("[role=option]") as HTMLElement;
    await fireEvent.click(row);
    await waitFor(() => expect(screen.getByRole("heading", { level: 1, name: subject })).toBeTruthy());
  }

  it("Label-Menü schließt beim Wechsel der Nachricht", async () => {
    render(Mailbox);
    await oeffne("Angebot");
    await waitFor(() => expect((screen.getByTestId("labels") as HTMLButtonElement).disabled).toBe(false));
    await fireEvent.click(screen.getByTestId("labels"));
    expect(screen.getByRole("checkbox", { name: "Wichtig" })).toBeTruthy();
    expect(screen.getByTestId("labels").getAttribute("aria-expanded")).toBe("true");
    await oeffne("Rechnung");
    await waitFor(() => expect(screen.queryByRole("checkbox", { name: "Wichtig" })).toBeNull());
    expect(screen.getByTestId("labels").getAttribute("aria-expanded")).toBe("false");
  });

  it("Reagieren oben in der Leiste, nicht mehr unter dem Betreff", async () => {
    render(Mailbox);
    await oeffne("Angebot");
    const knopf = screen.getByTestId("reagieren-leiste") as HTMLButtonElement;
    expect(knopf.closest("[role=toolbar]")).toBeTruthy();
    await waitFor(() => expect(knopf.disabled).toBe(false));
    // Unter dem Betreff nur noch die Reaktionen, kein Knopf.
    expect(screen.getByTestId("reaktionen")).toBeTruthy();
    expect(screen.queryByTestId("reagieren")).toBeNull();
    await fireEvent.click(knopf);
    expect(screen.getByRole("button", { name: "Feiern" }).getAttribute("aria-pressed")).toBe("true");
    await fireEvent.click(screen.getByRole("button", { name: "Herz" }));
    await waitFor(() => expect(api.reactToMessage).toHaveBeenCalledWith("a", 10, "❤️"));
    await waitFor(() => expect(screen.queryByTestId("reaktion-auswahl-leiste")).toBeNull());
    // Nachricht ohne Erlaubnis: Knopf gesperrt.
    await oeffne("Rechnung");
    await waitFor(() => expect((screen.getByTestId("reagieren-leiste") as HTMLButtonElement).disabled).toBe(true));
  });
});
