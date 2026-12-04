// Etappe 10: Kontakt aus Mail speichern (mit Dublettenprüfung), ICS-Import
// mit Vorschau und Abwahl, Zu-/Absage auf Einladungen, lokale Sammlungen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const termin = (index: number, summary: string, extra: Record<string, unknown> = {}) => ({
  index,
  uid: `${summary}@example.org`,
  summary,
  location: "Raum 3",
  description: "",
  allDay: false,
  start: 1_796_893_200,
  end: 1_796_896_800,
  startDate: null,
  endDate: null,
  recurring: false,
  organizer: { email: "bob@example.org", name: "Bob Beispiel", status: "accepted" },
  attendees: [{ email: "alice@example.org", name: "Alice", status: "needs-action" }],
  moreAttendees: 0,
  existing: [],
  ...extra,
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListCollections: vi.fn(async () => [
      { id: 1, accountId: "l", kind: "calendar", name: "Kalender (nur auf diesem Gerät)", color: null, enabled: true, count: 0, local: true },
      { id: 2, accountId: "l", kind: "addressbook", name: "Adressbuch (nur auf diesem Gerät)", color: null, enabled: true, count: 1, local: true },
      { id: 3, accountId: "d", kind: "calendar", name: "Arbeit", color: null, enabled: true, count: 4, local: false },
    ]),
    davContactsWithEmail: vi.fn(async () => []),
    davSaveContact: vi.fn(async () => ({ id: 9, outcome: "saved" })),
    davItem: vi.fn(async () => ({
      kind: "contact",
      id: 5,
      collectionId: 2,
      server: { fullName: "Bob B.", given: "Bob", family: "", org: "", emails: [{ kind: "work", value: "bob@example.org" }], phones: [], note: "" },
      mine: null,
      pending: null,
      pendingError: null,
    })),
    icsPreview: vi.fn(async () => ({
      method: "PUBLISH",
      events: [termin(0, "Erster"), termin(1, "Zweiter")],
      skipped: 1,
      invitedAs: null,
      cancelled: false,
      inviteCalendar: null,
    })),
    icsImport: vi.fn(async () => ({ imported: 1, queued: 0 })),
    inviteRespond: vi.fn(async () => ({ stored: "saved", encrypted: true })),
    davLocalGet: vi.fn(async () => false),
    davLocalSet: vi.fn(async () => {}),
    davListAccounts: vi.fn(async () => []),
    listAccounts: vi.fn(async () => [{ id: "m1", name: "Alice", email: "alice@example.org" }]),
    inviteCalendarGet: vi.fn(async () => null),
    inviteCalendarSet: vi.fn(async () => {}),
    notifyPreferencesGet: vi.fn(async () => ({ mail: true, mailLocked: true, reminders: true, remindersLocked: true, defaultAlarm: 15 })),
  };
});

import * as api from "./api";
import SaveContact from "./SaveContact.svelte";
import IcsImport from "./IcsImport.svelte";
import DavAccounts from "./DavAccounts.svelte";
import MessageView from "./MessageView.svelte";
import Toasts from "./Toasts.svelte";
import { addressOf } from "./format";
import { toasts } from "./toast.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  toasts.splice(0);
});
afterEach(cleanup);

describe("Kontakt aus E-Mail", () => {
  it("Kopf bietet Kontakt speichern für Absender und Empfänger", async () => {
    const onSaveContact = vi.fn();
    render(MessageView, {
      result: {
        state: "ok",
        view: {
          subject: "Hallo",
          from: "Bob Beispiel <bob@example.org>",
          to: "Carol <carol@example.org>",
          cc: "",
          date: 1_796_200_000,
          text: "x",
          truncated: false,
          fromHtml: false,
          hasHtml: false,
          attachments: [
            { index: 0, name: "einladung.ics", mime: "application/octet-stream", size: 900 },
            { index: 1, name: "bild.png", mime: "image/png", size: 10 },
          ],
        },
      },
      onSaveContact,
      onImportCalendar: () => {},
    });
    await fireEvent.click(screen.getByRole("button", { name: "Bob Beispiel als Kontakt speichern" }));
    expect(onSaveContact).toHaveBeenCalledWith("Bob Beispiel", "bob@example.org");
    await fireEvent.click(screen.getByRole("button", { name: "Carol als Kontakt speichern" }));
    expect(onSaveContact).toHaveBeenLastCalledWith("Carol", "carol@example.org");
    // Nur Kalenderanhänge bekommen „Als Termin importieren“.
    expect(screen.getAllByTestId("als-termin")).toHaveLength(1);
  });

  it("vorausgefüllt, neu anlegen, Bestätigung", async () => {
    render(Toasts);
    const onclose = vi.fn();
    render(SaveContact, { name: "Bob van Beispiel", email: "bob@example.org", onclose });
    const vor = (await screen.findByTestId("kontakt-vorname")) as HTMLInputElement;
    expect(vor.value).toBe("Bob van");
    expect((screen.getByTestId("kontakt-nachname") as HTMLInputElement).value).toBe("Beispiel");
    expect((screen.getByTestId("kontakt-email") as HTMLInputElement).value).toBe("bob@example.org");
    expect(screen.queryByTestId("dublette")).toBeNull();
    await fireEvent.click(screen.getByTestId("kontakt-anlegen"));
    await waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(api.davSaveContact).toHaveBeenCalledWith(2, null, expect.objectContaining({
      given: "Bob van",
      family: "Beispiel",
      emails: [{ kind: "other", value: "bob@example.org" }],
    }));
    expect(screen.getByTestId("toasts").textContent).toContain("Kontakt „Bob van Beispiel“ gespeichert.");
  });

  it("Dublette: vorhandenen Kontakt aktualisieren statt doppelt anlegen", async () => {
    vi.mocked(api.davContactsWithEmail).mockResolvedValueOnce([{ id: 5, collectionId: 2, name: "Bob B.", collection: "Adressbuch" }]);
    const onclose = vi.fn();
    render(SaveContact, { name: "Bob Beispiel", email: "bob@example.org", onclose });
    expect((await screen.findByTestId("dublette")).textContent).toContain("Bob B.");
    expect(screen.getByTestId("kontakt-anlegen").textContent).toContain("Trotzdem neu anlegen");
    await fireEvent.click(screen.getByTestId("dublette-aktualisieren"));
    await waitFor(() => expect(onclose).toHaveBeenCalled());
    // Leeres Feld (Nachname) ergänzt, vorhandene Angaben bleiben.
    expect(api.davSaveContact).toHaveBeenCalledWith(2, 5, expect.objectContaining({ given: "Bob", family: "Beispiel" }));
  });

  it("ohne Adressbuch: Hinweis statt Formular", async () => {
    vi.mocked(api.davListCollections).mockResolvedValueOnce([]);
    render(SaveContact, { name: "Bob", email: "bob@example.org", onclose: () => {} });
    expect(await screen.findByTestId("kein-adressbuch")).toBeTruthy();
    expect(screen.queryByTestId("kontakt-anlegen")).toBeNull();
  });

  it("reine Adresse aus Kopfzeilen", () => {
    expect(addressOf("Bob <bob@example.org>")).toBe("bob@example.org");
    expect(addressOf("carol@example.org")).toBe("carol@example.org");
    expect(addressOf("Unbekannt")).toBe("");
    expect(addressOf("<a b@example.org>")).toBe("");
  });
});

describe("ICS-Import", () => {
  it("Vorschau, Abwahl, Import nur der gewählten Termine", async () => {
    const onclose = vi.fn();
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose });
    expect(await screen.findAllByTestId("ics-termin")).toHaveLength(2);
    expect(screen.getByText(/nicht lesbar/)).toBeTruthy();
    expect(screen.getAllByText("Ort: Raum 3")).toHaveLength(2);
    const boxes = screen.getAllByTestId("ics-auswahl") as HTMLInputElement[];
    await fireEvent.click(boxes[0]!);
    expect(screen.getByTestId("ics-importieren").textContent).toContain("Termin übernehmen");
    await fireEvent.change(screen.getByTestId("ics-kalender"), { target: { value: "3" } });
    await fireEvent.click(screen.getByTestId("ics-importieren"));
    await waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(api.icsImport).toHaveBeenCalledWith("m1", 7, 0, 3, [1]);
  });

  it("nichts gewählt: Import gesperrt", async () => {
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose: () => {} });
    const boxes = (await screen.findAllByTestId("ics-auswahl")) as HTMLInputElement[];
    for (const b of boxes) await fireEvent.click(b);
    expect((screen.getByTestId("ics-importieren") as HTMLButtonElement).disabled).toBe(true);
  });

  it("ungültige Datei: klare Meldung", async () => {
    vi.mocked(api.icsPreview).mockRejectedValueOnce("Die Kalenderdatei ist zu groß (höchstens 1 MiB).");
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose: () => {} });
    expect((await screen.findByTestId("ics-fehler")).textContent).toContain("zu groß");
  });

  it("Einladung: Zusage speichert im vorgewählten Kalender", async () => {
    vi.mocked(api.icsPreview).mockResolvedValueOnce({
      method: "REQUEST",
      events: [termin(0, "Planung")],
      skipped: 0,
      invitedAs: "alice@example.org",
      cancelled: false,
      inviteCalendar: 3,
    });
    render(Toasts);
    const onclose = vi.fn();
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose });
    expect(await screen.findByRole("heading", { name: "Einladung" })).toBeTruthy();
    expect(screen.queryByTestId("ics-auswahl")).toBeNull();
    expect((screen.getByTestId("ics-kalender") as HTMLSelectElement).value).toBe("3");
    await fireEvent.click(screen.getByTestId("ics-zusagen"));
    await waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(api.inviteRespond).toHaveBeenCalledWith("m1", 7, 0, "accepted", 3);
    expect(screen.getByTestId("toasts").textContent).toContain("Zusage an den Organisator im Postausgang (verschlüsselt).");
  });

  it("Absage speichert nichts", async () => {
    vi.mocked(api.icsPreview).mockResolvedValueOnce({
      method: "REQUEST",
      events: [termin(0, "Planung")],
      skipped: 0,
      invitedAs: "alice@example.org",
      cancelled: false,
      inviteCalendar: null,
    });
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose: () => {} });
    await fireEvent.click(await screen.findByTestId("ics-absagen"));
    await waitFor(() => expect(api.inviteRespond).toHaveBeenCalledWith("m1", 7, 0, "declined", null));
  });

  it("abgesagter Termin wird nicht übernommen", async () => {
    vi.mocked(api.icsPreview).mockResolvedValueOnce({
      method: "CANCEL",
      events: [termin(0, "Planung")],
      skipped: 0,
      invitedAs: null,
      cancelled: true,
      inviteCalendar: null,
    });
    render(IcsImport, { accountId: "m1", messageId: 7, index: 0, onclose: () => {} });
    expect(await screen.findByTestId("ics-abgesagt")).toBeTruthy();
    expect(screen.queryByTestId("ics-importieren")).toBeNull();
    expect(screen.queryByTestId("ics-zusagen")).toBeNull();
  });
});

describe("Einstellungen Kalender & Kontakte", () => {
  it("lokale Sammlungen einschalten und Kalender für Einladungen wählen", async () => {
    render(DavAccounts);
    const sw = (await screen.findByTestId("lokal-schalter")) as HTMLInputElement;
    expect(sw.checked).toBe(false);
    await fireEvent.click(sw);
    await waitFor(() => expect(api.davLocalSet).toHaveBeenCalledWith(true));
    const sel = (await screen.findByTestId("einladung-kalender")) as HTMLSelectElement;
    await fireEvent.change(sel, { target: { value: "1" } });
    await waitFor(() => expect(api.inviteCalendarSet).toHaveBeenCalledWith("m1", 1));
    await fireEvent.change(sel, { target: { value: "" } });
    await waitFor(() => expect(api.inviteCalendarSet).toHaveBeenLastCalledWith("m1", null));
  });
});
