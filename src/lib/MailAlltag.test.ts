// Etappe 15: Verschieben, Archivieren, Markieren (Fahne, ungelesen) und
// Signatur je Konto.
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
    readMessage: vi.fn(async () => ({ state: "ok", view: { subject: "Angebot", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] }, crypto: null })),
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
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import { insertSignature } from "./format";
import { prefs } from "./prefs.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  liste = [{ ...zeile }];
  prefs.readerCollapsed = false;
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

async function geoeffnet() {
  render(Mailbox);
  await screen.findByText("Angebot", { selector: "h1" });
}

describe("Aktionen im Lesebereich", () => {
  it("Archivieren schließt die Nachricht", async () => {
    await geoeffnet();
    const b = screen.getByTestId("archivieren") as HTMLButtonElement;
    expect(b.disabled).toBe(false);
    liste = [];
    await fireEvent.click(b);
    await waitFor(() => expect(api.archiveMessages).toHaveBeenCalledWith("a", 1, [10]));
    await waitFor(() => expect(screen.queryByText("Angebot", { selector: "h1" })).toBeNull());
  });

  it("Verschieben in einen gewählten Ordner", async () => {
    await geoeffnet();
    await fireEvent.click(screen.getByTestId("verschieben"));
    const ziele = screen.getAllByTestId("ziel-ordner").map((b) => b.textContent);
    expect(ziele).toEqual(["Archiv", "Projekte"]);
    await fireEvent.click(screen.getAllByTestId("ziel-ordner")[1]!);
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("a", 1, [10], 6));
  });

  it("Markieren mit Fahne (aria-pressed)", async () => {
    await geoeffnet();
    const b = screen.getByTestId("markieren");
    expect(b.getAttribute("aria-pressed")).toBe("false");
    await fireEvent.click(b);
    await waitFor(() => expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [10], "flagged", true));
    await waitFor(() => expect(screen.getByTestId("markieren").getAttribute("aria-pressed")).toBe("true"));
  });

  it("Als ungelesen: wird nicht nach 3 s wieder gelesen", async () => {
    await geoeffnet();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByTestId("ungelesen"));
    await vi.advanceTimersByTimeAsync(10);
    await tick();
    expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [10], "seen", false);
    await vi.advanceTimersByTimeAsync(4000);
    await tick();
    expect(api.markRead).not.toHaveBeenCalled();
    expect(screen.getByTestId("ungelesen").getAttribute("aria-label")).toBe("Als gelesen markieren");
  });

  it("ohne Archivordner gesperrt", async () => {
    vi.mocked(api.listFolders).mockResolvedValue(ordner.filter((f) => f.specialUse !== "archive"));
    await geoeffnet();
    expect((screen.getByTestId("archivieren") as HTMLButtonElement).disabled).toBe(true);
    vi.mocked(api.listFolders).mockResolvedValue(ordner);
  });
});

describe("Signatur", () => {
  it("Einsetzen", () => {
    expect(insertSignature("", "Alice")).toBe("\n\n-- \nAlice");
    expect(insertSignature("\n\nBob schrieb:\n> Hallo", "Alice")).toBe("\n\n-- \nAlice\n\nBob schrieb:\n> Hallo");
    expect(insertSignature("x", "  ")).toBe("x");
  });

  it("neue Nachricht mit Signatur", async () => {
    await geoeffnet();
    await fireEvent.click(screen.getByRole("button", { name: "Neue Nachricht" }));
    await fireEvent.click(await screen.findByTestId("nur-text"));
    expect((screen.getByLabelText("Text") as HTMLTextAreaElement).value).toContain("-- \nAlice Beispiel\nTel. 0000");
  });
});
