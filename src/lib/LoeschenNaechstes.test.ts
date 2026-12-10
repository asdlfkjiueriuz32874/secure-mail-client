// Feature 46 (#155): Nach dem Löschen ist das nächste Element gewählt,
// geöffnet, fokussiert und sichtbar – Nachrichten (einzeln, mehrere, letztes
// Element) und Kontakte. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 4, unread: 0 },
  { id: 3, name: "Trash", displayName: "Trash", delimiter: "/", specialUse: "trash", selectable: true, total: 0, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok" as const, preview: "", encrypted: false, labels: [] as string[],
});
let zeilen = [zeile(10, "Eins"), zeile(11, "Zwei"), zeile(12, "Drei"), zeile(13, "Vier")];
let kontakte = [
  { id: 5, collectionId: 2, name: "Anna", subtitle: "", conflict: false },
  { id: 6, collectionId: 2, name: "Bernd", subtitle: "", conflict: false },
  { id: 7, collectionId: 2, name: "Clara", subtitle: "", conflict: false },
  { id: 8, collectionId: 2, name: "Dora", subtitle: "", conflict: false },
];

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
    deleteMessages: vi.fn(async (_a: string, _f: number, ids: number[]) => {
      zeilen = zeilen.filter((z) => !ids.includes(z.id));
      return "done";
    }),
    readMessage: vi.fn(async () => ({ state: "loading" })),
    getMessage: vi.fn(async () => ({ state: "loading" })),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    davListCollections: vi.fn(async () => [{ id: 2, accountId: "d1", kind: "addressbook", name: "Kontakte", color: null, enabled: true, count: 4 }]),
    davContacts: vi.fn(async () => kontakte),
    davItem: vi.fn(async (id: number) => ({
      kind: "contact", id, collectionId: 2, mine: null,
      server: { fullName: `K${id}`, given: `K${id}`, family: "", org: "", note: "", emails: [], phones: [], keys: [] },
    })),
    davDeleteItem: vi.fn(async (id: number) => {
      kontakte = kontakte.filter((k) => k.id !== id);
      return "sent";
    }),
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Privat", url: "https://dav.example.org/", username: "alice", lastSync: null, syncMinutes: 10 }]),
    onDavSync: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Contacts from "./Contacts.svelte";
import { nextAfterRemoval } from "./format";
import Mailbox from "./Mailbox.svelte";

const row = (text: string) => screen.getByText(text).closest('[role="option"]') as HTMLElement;
const selected = () => [...document.querySelectorAll('[role="option"][aria-selected="true"]')].map((e) => e.textContent?.trim() ?? "");

beforeEach(() => {
  vi.clearAllMocks();
  zeilen = [zeile(10, "Eins"), zeile(11, "Zwei"), zeile(12, "Drei"), zeile(13, "Vier")];
  kontakte = [
    { id: 5, collectionId: 2, name: "Anna", subtitle: "", conflict: false },
    { id: 6, collectionId: 2, name: "Bernd", subtitle: "", conflict: false },
    { id: 7, collectionId: 2, name: "Clara", subtitle: "", conflict: false },
    { id: 8, collectionId: 2, name: "Dora", subtitle: "", conflict: false },
  ];
});
afterEach(cleanup);

describe("Auswahl nach dem Entfernen (Regel)", () => {
  it("nächstes nach der letzten entfernten Position, sonst das neue letzte", () => {
    const o = [1, 2, 3, 4, 5];
    expect(nextAfterRemoval(o, [2])).toBe(3);
    expect(nextAfterRemoval(o, [2, 4])).toBe(5);
    expect(nextAfterRemoval(o, [4, 2])).toBe(5);
    expect(nextAfterRemoval(o, [5])).toBe(4);
    expect(nextAfterRemoval(o, [4, 5])).toBe(3);
    expect(nextAfterRemoval(o, [1, 2, 3, 4, 5])).toBeNull();
    expect(nextAfterRemoval(o, [9])).toBeNull();
    expect(nextAfterRemoval([], [1])).toBeNull();
  });
});

describe("Nachrichten", () => {
  it("Entf: nächste Nachricht gewählt, geöffnet und fokussiert", async () => {
    render(Mailbox);
    await screen.findByText("Eins");
    await fireEvent.click(row("Zwei"));
    row("Zwei").focus();
    await fireEvent.keyDown(row("Zwei"), { key: "Delete" });
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 1, [11], false));
    await waitFor(() => expect(screen.queryByText("Zwei")).toBeNull());
    await waitFor(() => expect(row("Drei").getAttribute("aria-selected")).toBe("true"));
    await waitFor(() => expect(document.activeElement).toBe(row("Drei")));
    expect(row("Drei").tabIndex).toBe(0);
    await waitFor(() => expect(api.readMessage).toHaveBeenLastCalledWith("a", 12));
  });

  it("letzte Nachricht gelöscht: neue letzte gewählt", async () => {
    render(Mailbox);
    await screen.findByText("Vier");
    await fireEvent.click(row("Vier"));
    await fireEvent.keyDown(row("Vier"), { key: "Delete" });
    await waitFor(() => expect(screen.queryByText("Vier")).toBeNull());
    await waitFor(() => expect(selected()).toEqual([expect.stringContaining("Drei")]));
    await waitFor(() => expect(document.activeElement).toBe(row("Drei")));
  });

  it("mehrere gelöscht: Element nach der letzten gelöschten Position", async () => {
    render(Mailbox);
    await screen.findByText("Eins");
    await fireEvent.click(row("Eins"));
    await fireEvent.click(row("Drei"), { ctrlKey: true });
    await fireEvent.keyDown(row("Drei"), { key: "Delete" });
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 1, [10, 12], false));
    await waitFor(() => expect(screen.queryByText("Drei")).toBeNull());
    await waitFor(() => expect(selected()).toEqual([expect.stringContaining("Vier")]));
    await waitFor(() => expect(document.activeElement).toBe(row("Vier")));
  });

  it("Fehler beim Löschen: Auswahl bleibt, nichts Neues geöffnet", async () => {
    vi.mocked(api.deleteMessages).mockRejectedValueOnce("Keine Verbindung zum Server.");
    render(Mailbox);
    await screen.findByText("Eins");
    await fireEvent.click(row("Zwei"));
    await fireEvent.keyDown(row("Zwei"), { key: "Delete" });
    expect(await screen.findByText(/Keine Verbindung/)).toBeTruthy();
    expect(row("Zwei").getAttribute("aria-selected")).toBe("true");
    expect(api.readMessage).not.toHaveBeenCalledWith("a", 12);
  });
});

describe("Kontakte", () => {
  it("Entf bei einem Kontakt: nächster Kontakt gewählt und fokussiert", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Bernd");
    await fireEvent.click(row("Bernd"));
    await screen.findByTestId("kontakt-bearbeiten");
    await fireEvent.keyDown(row("Bernd"), { key: "Delete" });
    await fireEvent.keyDown(row("Bernd"), { key: "Delete" });
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledWith(6));
    await waitFor(() => expect(screen.queryByText("Bernd")).toBeNull());
    await waitFor(() => expect(row("Clara").getAttribute("aria-selected")).toBe("true"));
    await waitFor(() => expect(document.activeElement).toBe(row("Clara")));
    await waitFor(() => expect(api.davItem).toHaveBeenLastCalledWith(7));
  });

  it("mehrere gelöscht: Kontakt nach der letzten gelöschten Position", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Anna");
    await fireEvent.click(row("Anna"));
    await fireEvent.click(row("Bernd"), { shiftKey: true });
    await fireEvent.keyDown(row("Bernd"), { key: "Delete" });
    await fireEvent.click(await screen.findByTestId("kontakte-loeschen"));
    await waitFor(() => expect(api.davDeleteItem).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(row("Clara").getAttribute("aria-selected")).toBe("true"));
    await waitFor(() => expect(document.activeElement).toBe(row("Clara")));
  });

  it("letzter Kontakt gelöscht: neuer letzter gewählt", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Dora");
    await fireEvent.click(row("Dora"));
    await screen.findByTestId("kontakt-bearbeiten");
    await fireEvent.keyDown(row("Dora"), { key: "Delete" });
    await fireEvent.keyDown(row("Dora"), { key: "Delete" });
    await waitFor(() => expect(screen.queryByText("Dora")).toBeNull());
    await waitFor(() => expect(row("Clara").getAttribute("aria-selected")).toBe("true"));
  });
});

describe("Feature 45: Tooltip an den Symbolen", () => {
  it("beantwortet und weitergeleitet mit Text-Alternative und Tooltip", async () => {
    const { default: MessageList } = await import("./MessageList.svelte");
    render(MessageList, {
      title: "Posteingang", subtitle: "", selectedId: null, readerCollapsed: false, onopen: () => {}, ontogglereader: () => {},
      messages: [{ ...zeile(1, "Antwort"), answered: true, forwarded: true }],
    });
    const b = screen.getByTestId("beantwortet");
    const w = screen.getByTestId("weitergeleitet");
    expect(b.title).toBe("Beantwortet");
    expect(w.title).toBe("Weitergeleitet");
    expect(b.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("beantwortet");
    expect(w.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("weitergeleitet");
  });
});
