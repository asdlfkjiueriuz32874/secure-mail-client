// Wechsel zwischen Ordnern und Postausgang/lokalen Entwürfen: Die Liste
// zeigt immer den gewählten Ort; nichts Altes bleibt stehen.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 2, name: "Entwürfe", displayName: "Entwürfe", specialUse: "drafts", selectable: true, total: 0, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
});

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
    listMessages: vi.fn(async (_a: string, f: number) => (f === 1 ? [zeile(10, "Im Posteingang")] : [])),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    onOutbox: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 2, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    listOutbox: vi.fn(async () => [
      { id: 7, subject: "Test 123", recipients: 1, status: "queued", sentCopy: false, error: "Server nicht erreichbar.", created: 1_796_464_000 },
    ]),
    listDrafts: vi.fn(async () => []),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

const liste = () => screen.getByRole("region", { name: "Nachrichten" });

describe("Ordnerwechsel", () => {
  it("Postausgang steht in der Liste mit eigenem Titel, nicht der vorige Ordner", async () => {
    render(Mailbox);
    await waitFor(() => expect(within(liste()).getByRole("heading", { level: 2 }).textContent).toBe("Entwürfe"));
    await fireEvent.click(screen.getByRole("button", { name: "Postausgang" }));
    await waitFor(() => expect(within(liste()).getByRole("heading", { level: 2 }).textContent).toBe("Postausgang"));
    expect(within(liste()).getByText("Test 123")).toBeTruthy();
    expect(within(liste()).queryByText("Keine Nachrichten in diesem Ordner.")).toBeNull();
    // Rechts kein Postausgang, sondern leerer Lesebereich.
    expect(screen.getByText("Keine Nachricht ausgewählt.")).toBeTruthy();
    expect(screen.getAllByText("Test 123")).toHaveLength(1);
    expect(api.listOutbox).toHaveBeenCalledWith("a");
  });

  it("hin und her: Posteingang, Postausgang, Posteingang", async () => {
    render(Mailbox);
    await waitFor(() => expect(screen.getByRole("button", { name: "Postausgang" })).toBeTruthy());
    await fireEvent.click(screen.getByRole("button", { name: /^(?:INBOX|Posteingang)/ }));
    expect(await within(liste()).findByText("Im Posteingang")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Postausgang" }));
    await waitFor(() => expect(within(liste()).queryByText("Im Posteingang")).toBeNull());
    expect(within(liste()).getByText("Test 123")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: /^(?:INBOX|Posteingang)/ }));
    expect(await within(liste()).findByText("Im Posteingang")).toBeTruthy();
    expect(within(liste()).queryByText("Test 123")).toBeNull();
    expect(screen.getByRole("button", { name: /^(?:INBOX|Posteingang)/ }).getAttribute("aria-current")).toBe("true");
  });

  it("lokale Entwürfe ebenfalls in der Liste", async () => {
    render(Mailbox);
    await waitFor(() => expect(within(liste()).getByRole("heading", { level: 2 }).textContent).toBe("Entwürfe"));
    await fireEvent.click(screen.getByRole("button", { name: "Entwürfe (lokal)" }));
    await waitFor(() => expect(within(liste()).getByRole("heading", { level: 2 }).textContent).toBe("Entwürfe (lokal)"));
    expect(within(liste()).getByText("Keine Entwürfe.")).toBeTruthy();
  });
});
