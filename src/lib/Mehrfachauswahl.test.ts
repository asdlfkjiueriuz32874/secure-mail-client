// Mehrfachauswahl und Entf: Nachrichten (Umschalt, Strg/⌘, Kästchen,
// Strg/⌘+A, Esc, Sammelaktionen), Kontakte (mehrere löschen nach
// Bestätigung), Kalender (Entf über den Detailbereich).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 4, unread: 0 },
  { id: 3, name: "Trash", displayName: "Trash", delimiter: "/", specialUse: "trash", selectable: true, total: 0, unread: 0 },
  { id: 4, name: "Projekte", displayName: "Projekte", delimiter: "/", specialUse: null, selectable: true, total: 0, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok" as const, preview: "", encrypted: false, labels: [] as string[],
});
const zeilen = [zeile(10, "Eins"), zeile(11, "Zwei"), zeile(12, "Drei"), zeile(13, "Vier")];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [
      {
        id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org",
        imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
        smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
      },
    ]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async (_a: string, f: number) => (f === 1 ? zeilen : [])),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    deleteMessages: vi.fn(async () => "done"),
    moveMessages: vi.fn(async () => 2),
    getMessage: vi.fn(async () => ({ state: "loading" })),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    // Kontakte
    davListCollections: vi.fn(async () => [{ id: 2, accountId: "d1", kind: "addressbook", name: "Kontakte", color: null, enabled: true, count: 3 }]),
    davContacts: vi.fn(async () => [
      { id: 5, collectionId: 2, name: "Anna", subtitle: "", conflict: false },
      { id: 6, collectionId: 2, name: "Bernd", subtitle: "", conflict: false },
      { id: 7, collectionId: 2, name: "Clara", subtitle: "", conflict: false },
    ]),
    davItem: vi.fn(async (id: number) => ({
      kind: "contact", id, collectionId: 2, mine: null,
      server: { fullName: "X", given: "X", family: "", org: "", note: "", emails: [], phones: [], keys: [] },
    })),
    davDeleteItem: vi.fn(async () => "sent"),
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Privat", url: "https://dav.example.org/", username: "alice", lastSync: null, syncMinutes: 10 }]),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Contacts from "./Contacts.svelte";
import Mailbox from "./Mailbox.svelte";

const row = (subject: string) => screen.getByText(subject).closest('[role="option"]') as HTMLElement;

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Nachrichten: Mehrfachauswahl", () => {
  it("Umschalt wählt einen Bereich, Entf verschiebt in den Papierkorb", async () => {
    render(Mailbox);
    await screen.findByText("Eins");
    expect(screen.getByRole("listbox", { name: /INBOX|Posteingang/ }).getAttribute("aria-multiselectable")).toBe("true");
    await fireEvent.click(row("Eins"));
    await fireEvent.click(row("Drei"), { shiftKey: true });
    expect(row("Eins").getAttribute("aria-selected")).toBe("true");
    expect(row("Zwei").getAttribute("aria-selected")).toBe("true");
    expect(row("Drei").getAttribute("aria-selected")).toBe("true");
    expect(row("Vier").getAttribute("aria-selected")).toBe("false");
    expect((await screen.findByTestId("mehrfachauswahl")).textContent).toContain("3 Nachrichten ausgewählt");
    await fireEvent.keyDown(row("Drei"), { key: "Delete" });
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 1, [10, 11, 12], false));
    await waitFor(() => expect(screen.queryByText("Zwei")).toBeNull());
    expect(screen.getByText("Vier")).toBeTruthy();
  });

  it("Strg/⌘ und Kästchen schalten einzeln; verschieben; Esc hebt auf", async () => {
    render(Mailbox);
    await screen.findByText("Eins");
    await fireEvent.click(row("Zwei"), { ctrlKey: true });
    await fireEvent.click(row("Vier"), { metaKey: true });
    expect((await screen.findByTestId("mehrfachauswahl")).textContent).toContain("2 Nachrichten");
    const kaestchen = row("Eins").querySelector<HTMLInputElement>('[data-testid="auswahl"]')!;
    await fireEvent.click(kaestchen);
    expect(screen.getByTestId("mehrfachauswahl").textContent).toContain("3 Nachrichten");
    await fireEvent.click(kaestchen);
    expect(screen.getByTestId("mehrfachauswahl").textContent).toContain("2 Nachrichten");
    await fireEvent.change(screen.getByTestId("mehrere-verschieben"), { target: { value: "4" } });
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("a", 1, [11, 13], 4));
    // Strg/⌘+A und Esc
    await fireEvent.keyDown(row("Eins"), { key: "a", ctrlKey: true });
    expect(screen.getByTestId("mehrfachauswahl").textContent).toContain("Nachrichten ausgewählt");
    await fireEvent.keyDown(row("Eins"), { key: "Escape" });
    expect(screen.queryByTestId("mehrfachauswahl")).toBeNull();
  });

  it("Umschalt+Pfeil erweitert; im Papierkorb erst nach Bestätigung", async () => {
    vi.mocked(api.uiSelectionGet).mockResolvedValueOnce({ accountId: "a", folderId: 3, messageId: null });
    vi.mocked(api.listMessages).mockImplementation(async () => zeilen);
    render(Mailbox);
    await screen.findByText("Eins");
    await fireEvent.click(row("Eins"));
    row("Eins").focus();
    await fireEvent.keyDown(row("Eins"), { key: "ArrowDown", shiftKey: true });
    expect(row("Zwei").getAttribute("aria-selected")).toBe("true");
    await fireEvent.keyDown(row("Zwei"), { key: "Delete" });
    expect(api.deleteMessages).not.toHaveBeenCalled();
    expect((await screen.findByTestId("loeschen-hinweis-mehrere")).textContent).toContain("2 Nachrichten");
    await fireEvent.click(screen.getByRole("button", { name: "Endgültig löschen" }));
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 3, [10, 11], true));
    vi.mocked(api.listMessages).mockImplementation(async (_a: string, f: number) => (f === 1 ? zeilen : []));
  });
});

describe("Kontakte: Mehrfachauswahl", () => {
  it("mehrere löschen erst nach Bestätigung", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Anna");
    await fireEvent.click(row("Anna"));
    await fireEvent.click(row("Clara"), { shiftKey: true });
    const bulk = await screen.findByTestId("kontakte-mehrfach");
    expect(bulk.textContent).toContain("3 Kontakte ausgewählt");
    await fireEvent.keyDown(row("Clara"), { key: "Delete" });
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    expect(bulk.textContent).toContain("wirklich löschen");
    await fireEvent.click(screen.getByTestId("kontakte-loeschen"));
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledTimes(3));
  });

  it("Entf bei einem Kontakt fragt im Detailbereich nach", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Bernd");
    await fireEvent.click(row("Bernd"));
    await screen.findByTestId("kontakt-bearbeiten");
    await fireEvent.keyDown(row("Bernd"), { key: "Delete" });
    expect(await screen.findByText(/Kontakt wirklich löschen/)).toBeTruthy();
    expect(api.davDeleteItem).not.toHaveBeenCalled();
    await fireEvent.keyDown(row("Bernd"), { key: "Delete" });
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(6));
  });
});
