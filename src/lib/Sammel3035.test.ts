// Sammel-PR (Issues #117–#121): Links im Termin (Bug 30), Labels im
// Lesebereich (Feature 32), Erinnerung je Termin (Feature 38), Spam-/Virus-
// Score in Regeln (Feature 37), Umfang des Abgleichs (Feature 35).
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventView } from "./api";

const konto = {
  id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org",
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
};
const kalender = [{ id: 8, accountId: "d", kind: "calendar", name: "Arbeit", color: null, enabled: true, count: 3, local: false, readonly: false }];
let termin: EventView;
const basis = (): EventView => ({
  summary: "Abstimmung", location: "", allDay: false, start: 1_796_630_400, end: 1_796_632_200,
  startDate: null, endDate: null, recurring: false,
  description: "Einwahl: https://meet.example.org/raum?id=7",
  links: ["https://meet.example.org/raum?id=7", "https://www.example.com/doku"],
  alarm: { kind: "before", minutes: 15 },
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [konto]),
    notifyPreferencesGet: vi.fn(async () => ({ defaultAlarm: 30 })),
    davItem: vi.fn(async () => ({ kind: "event", id: 50, collectionId: 8, server: termin, mine: null, pending: null, pendingError: null })),
    davSaveEvent: vi.fn(async () => ({ id: 50, outcome: "sent" })),
    davOpenLink: vi.fn(async () => {}),
    rulesList: vi.fn(async () => []),
    listFolders: vi.fn(async () => [{ id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 0, unread: 0, delimiter: "/" }]),
    labelsList: vi.fn(async () => []),
    rulesLog: vi.fn(async () => []),
    rulesSave: vi.fn(async (r: unknown) => ({ ...(r as object), id: "r1" })),
    addAccount: vi.fn(async () => ({ account: konto, credentialsPersistent: true })),
    accountSyncSinceGet: vi.fn(async () => 1_765_065_600),
    accountSyncSinceSet: vi.fn(async (_a: string, m: number | null) => (m === null ? null : 1_788_739_200)),
    mailSyncInfo: vi.fn(async () => [{ accountId: "a", syncMinutes: 1, lastSync: null }]),
  };
});

import * as api from "./api";
import EventPanel from "./EventPanel.svelte";
import MessageView from "./MessageView.svelte";
import RulesSettings from "./RulesSettings.svelte";
import Accounts from "./Accounts.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  termin = basis();
});
afterEach(cleanup);

const panel = () =>
  render(EventPanel, { itemId: 50, day: null, calendars: kalender as api.DavCollection[], onclose: () => {}, onchanged: () => {} });

describe("Bug 30: Links im Termin", () => {
  it("Liste mit Ziel, Öffnen erst nach Bestätigung über den Kern", async () => {
    panel();
    const liste = await screen.findByTestId("termin-links");
    expect([...liste.querySelectorAll('[data-testid="termin-link-ziel"]')].map((e) => e.textContent)).toEqual([
      "https://meet.example.org/raum?id=7",
      "https://www.example.com/doku",
    ]);
    await fireEvent.click(screen.getAllByTestId("termin-link-oeffnen")[1]!);
    expect(api.davOpenLink).not.toHaveBeenCalled();
    expect(screen.getByRole("group", { name: "Link öffnen bestätigen" }).textContent).toContain("https://www.example.com/doku");
    await fireEvent.click(screen.getByTestId("termin-link-ja"));
    // Nur Nummer und Termin; die Adresse bestimmt der Kern.
    expect(api.davOpenLink).toHaveBeenCalledWith(50, 2);
  });

  it("ohne Links keine Liste; Fehler wird angezeigt", async () => {
    termin = { ...basis(), links: [] };
    panel();
    await screen.findByText("Abstimmung");
    expect(screen.queryByTestId("termin-links")).toBeNull();
    cleanup();
    termin = basis();
    vi.mocked(api.davOpenLink).mockRejectedValueOnce("Nicht gefunden.");
    panel();
    await fireEvent.click((await screen.findAllByTestId("termin-link-oeffnen"))[0]!);
    await fireEvent.click(screen.getByTestId("termin-link-ja"));
    expect((await screen.findByRole("alert")).textContent).toContain("Nicht gefunden");
  });
});

describe("Feature 38: Erinnerung je Termin", () => {
  it("Anzeige, Auswahl im Editor, nur Änderungen werden gesendet", async () => {
    panel();
    expect((await screen.findByTestId("termin-erinnerung")).textContent).toContain("15 Minuten vorher");
    await fireEvent.click(screen.getByTestId("termin-bearbeiten"));
    const sel = screen.getByTestId("erinnerung") as HTMLSelectElement;
    expect(sel.value).toBe("15");
    expect([...sel.options].map((o) => o.value)).toEqual(["default", "none", "15", "30", "60", "1440"]);
    await waitFor(() => expect(sel.options[0]!.textContent).toContain("30 Minuten vorher"));
    // Unverändert: keine Erinnerung im Auftrag.
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalledTimes(1));
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![2]).not.toHaveProperty("alarm");
  });

  it("„Keine“ und „1 Tag“ werden als Wahl gesendet", async () => {
    panel();
    await fireEvent.click(await screen.findByTestId("termin-bearbeiten"));
    await fireEvent.change(screen.getByTestId("erinnerung"), { target: { value: "none" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![2]).toMatchObject({ alarm: { kind: "none" } });
    cleanup();
    vi.mocked(api.davSaveEvent).mockClear();
    panel();
    await fireEvent.click(await screen.findByTestId("termin-bearbeiten"));
    await fireEvent.change(screen.getByTestId("erinnerung"), { target: { value: "1440" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.davSaveEvent).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveEvent).mock.calls[0]![2]).toMatchObject({ alarm: { kind: "before", minutes: 1440 } });
  });

  it("fremde Erinnerung bleibt wählbar „wie bisher“", async () => {
    termin = { ...basis(), alarm: { kind: "custom" } };
    panel();
    expect((await screen.findByTestId("termin-erinnerung")).textContent).toContain("Eigene Erinnerung");
    await fireEvent.click(screen.getByTestId("termin-bearbeiten"));
    const sel = screen.getByTestId("erinnerung") as HTMLSelectElement;
    expect(sel.value).toBe("custom");
  });
});

describe("Feature 32: Labels im Lesebereich", () => {
  const result = {
    state: "ok",
    view: { subject: "Angebot", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
    crypto: null,
  } as unknown as api.ReadResult;

  it("farbige Badges unter den Adressen, entfernen per Klick", async () => {
    const onRemoveLabel = vi.fn();
    render(MessageView, {
      result,
      labels: [
        { keyword: "Wichtig", name: "Wichtig", color: "var(--cal-red)" },
        { keyword: "Privat", name: "Privat", color: null },
      ],
      onRemoveLabel,
    });
    const liste = screen.getByTestId("nachricht-labels");
    const items = within(liste).getAllByTestId("nachricht-label");
    expect(items.map((i) => i.textContent?.trim())).toEqual(["Wichtig", "Privat"]);
    expect(items[0]!.querySelector(".ldot")!.getAttribute("style")).toContain("var(--cal-red)");
    expect(items[1]!.querySelector(".ldot")).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Label Wichtig entfernen" }));
    expect(onRemoveLabel).toHaveBeenCalledWith("Wichtig");
  });

  it("ohne Labels keine Liste", () => {
    render(MessageView, { result });
    expect(screen.queryByTestId("nachricht-labels")).toBeNull();
  });
});

describe("Feature 37: Spam-/Virus-Score in Regeln", () => {
  it("Bedingung Spam-Score und Virus werden als Wert gespeichert", async () => {
    render(RulesSettings);
    // Erst nach dem Laden (onMount legt einen Entwurf an).
    await screen.findByTestId("regel-name");
    await fireEvent.click(screen.getByTestId("regel-neu"));
    await fireEvent.input(screen.getByTestId("regel-name"), { target: { value: "Spam" } });
    await fireEvent.change(screen.getByRole("combobox", { name: "Bedingung 1" }), { target: { value: "spamScore" } });
    expect((screen.getByTestId("score-kopfzeile") as HTMLInputElement).value).toBe("X-Spam-Status");
    expect(screen.getByTestId("score-hinweis")).toBeTruthy();
    await fireEvent.change(screen.getByTestId("score-vergleich"), { target: { value: "ge" } });
    await fireEvent.input(screen.getByTestId("score-wert"), { target: { value: "7.5" } });
    await fireEvent.click(screen.getByText("+ Bedingung"));
    await fireEvent.change(screen.getByRole("combobox", { name: "Bedingung 2" }), { target: { value: "virus" } });
    // Trennzeichen in der Eingabe werden entfernt.
    await fireEvent.input(screen.getByTestId("score-kopfzeile"), { target: { value: "X-Spam|Score" } });
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    await waitFor(() => expect(api.rulesSave).toHaveBeenCalled());
    const r = vi.mocked(api.rulesSave).mock.calls[0]![0];
    expect(r.conditions).toEqual([
      { field: "spamScore", value: "X-SpamScore|ge|7.5" },
      { field: "virus", value: "X-Virus-Status" },
    ]);
  });
});

describe("Feature 35: Umfang des Abgleichs", () => {
  it("neues Konto: Standard letzte 12 Monate, wahlweise alle", async () => {
    render(Accounts);
    await fireEvent.click(await screen.findByRole("button", { name: "Konto hinzufügen" }));
    expect((screen.getByTestId("umfang-anzahl") as HTMLInputElement).value).toBe("12");
    const fill = async () => {
      await fireEvent.input(screen.getByLabelText("Name des Kontos"), { target: { value: "Alice" } });
      await fireEvent.input(screen.getByLabelText("E-Mail-Adresse"), { target: { value: "alice@example.org" } });
      await fireEvent.input(screen.getByLabelText("Benutzername"), { target: { value: "alice@example.org" } });
      await fireEvent.input(screen.getByTestId("passwort"), { target: { value: "x" } });
      for (const [i, v] of ["imap.example.org", "smtp.example.org"].entries()) {
        await fireEvent.input(screen.getAllByLabelText("Server")[i]!, { target: { value: v } });
      }
    };
    await fill();
    await fireEvent.input(screen.getByTestId("umfang-anzahl"), { target: { value: "6" } });
    await fireEvent.click(screen.getByText("Prüfen und speichern"));
    await waitFor(() => expect(api.addAccount).toHaveBeenCalled());
    expect(vi.mocked(api.addAccount).mock.calls[0]![2]).toBe(6);

    await fireEvent.click(await screen.findByRole("button", { name: "Konto hinzufügen" }));
    await fill();
    await fireEvent.click(screen.getByTestId("umfang-alle"));
    await fireEvent.click(screen.getByText("Prüfen und speichern"));
    await waitFor(() => expect(api.addAccount).toHaveBeenCalledTimes(2));
    expect(vi.mocked(api.addAccount).mock.calls[1]![2]).toBeNull();
  });

  it("ungültige Monatszahl wird abgewiesen", async () => {
    render(Accounts);
    await fireEvent.click(await screen.findByRole("button", { name: "Konto hinzufügen" }));
    await fireEvent.input(screen.getByTestId("umfang-anzahl"), { target: { value: "500" } });
    await fireEvent.submit(screen.getByTestId("umfang-neu").closest("form")!);
    expect((await screen.findByRole("alert")).textContent).toContain("1 bis 120");
    expect(api.addAccount).not.toHaveBeenCalled();
  });

  it("Kontoeinstellung zeigt den Stichtag und ändert ihn", async () => {
    render(Accounts);
    const sel = (await screen.findByTestId("abgleich-umfang")) as HTMLSelectElement;
    await waitFor(() => expect(sel.options[0]!.textContent).toContain("Nachrichten ab"));
    await fireEvent.change(sel, { target: { value: "all" } });
    expect(api.accountSyncSinceSet).toHaveBeenCalledWith("a", null);
    expect((await screen.findByRole("status")).textContent).toContain("ältere werden beim nächsten Abgleich nachgeladen");
    await fireEvent.change(sel, { target: { value: "3" } });
    expect(api.accountSyncSinceSet).toHaveBeenCalledWith("a", 3);
  });
});
