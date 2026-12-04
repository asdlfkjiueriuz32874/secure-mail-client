// Etappe 18: Suchfilter (Hinweis) und Server-Suche mit Zielanzeige vorab.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Folder } from "./api";

const ordner: Folder[] = [
  { id: 1, name: "INBOX", delimiter: "/", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 4, name: "Archiv", delimiter: "/", displayName: "Archiv", specialUse: "archive", selectable: true, total: 0, unread: 0 },
  { id: 6, name: "Projekte", delimiter: "/", displayName: "Projekte", specialUse: null, selectable: true, total: 0, unread: 0 },
];
const zeile = { id: 10, subject: "Angebot", from: "bob@example.org", date: null, seen: true, flagged: false, answered: false, hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false };
let liste = [zeile];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [{ id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" }]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async () => liste),
    readMessage: vi.fn(async () => ({ state: "ok", view: { subject: "Angebot", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, hasHtml: false, attachments: [] }, crypto: null })),
    markRead: vi.fn(async () => ({ changed: true })),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: 10 })),
    uiSelectionSet: vi.fn(async () => {}),
    moveMessages: vi.fn(async () => 1),
    archiveMessages: vi.fn(async () => 1),
    setMessageFlag: vi.fn(async () => 1),
    accountSignatureGet: vi.fn(async () => "Alice Beispiel\nTel. 0000"),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [] })),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    searchMessages: vi.fn(async () => ({ hits: [], pending: 0 })),
    serverSearch: vi.fn(async () => ({
      hits: [{ ...zeile, id: 77, subject: "Altes Angebot", accountId: "a", folderId: 1, folder: "INBOX", snippet: "" }],
      pending: 0,
    })),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import { prefs } from "./prefs.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  liste = [{ ...zeile }];
  prefs.readerCollapsed = false;
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(cleanup);

async function suchen(text: string) {
  render(Mailbox);
  await screen.findByText("Angebot", { selector: "h1" });
  await fireEvent.input(screen.getByTestId("suche"), { target: { value: text } });
  await waitFor(() => expect(api.searchMessages).toHaveBeenCalled());
}

describe("Suche", () => {
  it("zeigt die Filter und lokal zuerst", async () => {
    await suchen("from:bob has:attachment");
    expect(api.searchMessages).toHaveBeenLastCalledWith("from:bob has:attachment", "a", 1);
    expect(screen.getByText(/Filter:/).textContent).toContain("has:attachment");
    expect(api.serverSearch).not.toHaveBeenCalled();
  });

  it("Server-Suche: Ziel vorab sichtbar, erst auf Klick", async () => {
    await suchen("from:bob angebot");
    const b = await screen.findByTestId("server-suche");
    expect(b.textContent).toContain("Auf dem Server suchen in Alice · Posteingang");
    expect(screen.getByText(/Suchbegriffe gehen an den Server/)).toBeTruthy();
    expect(api.serverSearch).not.toHaveBeenCalled();
    await fireEvent.click(b);
    await waitFor(() => expect(api.serverSearch).toHaveBeenCalledWith("from:bob angebot", "a", 1));
    expect(await screen.findByText("Altes Angebot")).toBeTruthy();
    expect(screen.getByTestId("server-ergebnis").textContent).toContain("vom Server, in Alice · Posteingang");
    expect(screen.queryByTestId("server-suche")).toBeNull();
  });

  it("Neue Eingabe: wieder lokal, Server-Ergebnis verworfen", async () => {
    await suchen("angebot");
    await fireEvent.click(await screen.findByTestId("server-suche"));
    await screen.findByTestId("server-ergebnis");
    vi.mocked(api.searchMessages).mockClear();
    await fireEvent.input(screen.getByTestId("suche"), { target: { value: "angebot2" } });
    await waitFor(() => expect(api.searchMessages).toHaveBeenCalledWith("angebot2", "a", 1));
    await waitFor(() => expect(screen.queryByTestId("server-ergebnis")).toBeNull());
    expect(screen.queryByText("Altes Angebot")).toBeNull();
  });

  it("Fehler der Server-Suche wird angezeigt", async () => {
    vi.mocked(api.serverSearch).mockRejectedValueOnce("Für die Server-Suche bitte ein Wort angeben.");
    await suchen("has:attachment");
    await fireEvent.click(await screen.findByTestId("server-suche"));
    expect((await screen.findByText(/Für die Server-Suche/)).textContent).toContain("bitte");
  });
});
