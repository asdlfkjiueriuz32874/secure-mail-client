// Nachrichtenliste: Rechtsklick „Als gelesen/ungelesen markieren“ für eine
// Nachricht oder die Mehrfachauswahl; Tastatur, Esc, Fehlerfall.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Folder } from "./api";

const ordner: Folder[] = [
  { id: 1, name: "INBOX", delimiter: "/", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 3, unread: 2 },
];
const zeile = (id: number, subject: string, seen: boolean) => ({
  id, subject, from: "bob@example.org", date: null, seen, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
});
let liste = [zeile(10, "Erste", false), zeile(11, "Zweite", false), zeile(12, "Dritte", true)];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [{ id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" }]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async () => liste),
    readMessage: vi.fn(async () => ({ state: "ok", view: { subject: "x", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] }, crypto: null })),
    markRead: vi.fn(async () => ({ changed: true })),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    setMessageFlag: vi.fn(async () => 1),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

const row = (text: string) => screen.getByText(text).closest<HTMLElement>('[role="option"]')!;

beforeEach(() => {
  vi.clearAllMocks();
  liste = [zeile(10, "Erste", false), zeile(11, "Zweite", false), zeile(12, "Dritte", true)];
});
afterEach(cleanup);

describe("Kontextmenü der Nachrichtenliste", () => {
  it("Rechtsklick: ungelesene Nachricht als gelesen markieren", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    await fireEvent.contextMenu(row("Erste"), { clientX: 50, clientY: 60 });
    const menu = await screen.findByRole("menu");
    expect(screen.queryByTestId("ctx-ungelesen")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("ctx-gelesen")));
    await fireEvent.click(screen.getByRole("menuitem", { name: /Als gelesen markieren/ }));
    expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [10], "seen", true);
    expect(menu.isConnected).toBe(false);
    await waitFor(() => expect(row("Erste").querySelector(".dot")).toBeNull());
    // Öffnet die Nachricht nicht.
    expect(api.readMessage).not.toHaveBeenCalled();
  });

  it("gelesene Nachricht: nur „Als ungelesen“", async () => {
    render(Mailbox);
    await screen.findByText("Dritte");
    await fireEvent.contextMenu(row("Dritte"));
    await fireEvent.click(await screen.findByTestId("ctx-ungelesen"));
    expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [12], "seen", false);
    await waitFor(() => expect(row("Dritte").querySelector(".dot")).toBeTruthy());
  });

  it("Mehrfachauswahl: wirkt auf alle markierten Nachrichten", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    await fireEvent.click(row("Erste"), { ctrlKey: true });
    await fireEvent.click(row("Zweite"), { ctrlKey: true });
    await fireEvent.click(row("Dritte"), { ctrlKey: true });
    await fireEvent.contextMenu(row("Zweite"));
    expect(screen.getByTestId("ctx-gelesen").textContent).toContain("(3)");
    expect(screen.getByTestId("ctx-ungelesen")).toBeTruthy();
    await fireEvent.click(screen.getByTestId("ctx-gelesen"));
    expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [10, 11, 12], "seen", true);
  });

  it("Tastatur: Umschalt+F10 öffnet, Pfeile wechseln, Esc schließt ohne Aktion", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    await fireEvent.click(row("Dritte"), { ctrlKey: true });
    await fireEvent.click(row("Erste"), { ctrlKey: true });
    const r = row("Erste");
    r.focus();
    await fireEvent.keyDown(r, { key: "F10", shiftKey: true });
    const menu = await screen.findByRole("menu");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("ctx-gelesen")));
    await fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByTestId("ctx-ungelesen"));
    // #169 (Anpassung mit Zustimmung von Andreas): Markieren und Löschen
    // stehen im selben Menü; die Pfeiltasten laufen über alle Einträge.
    await fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByTestId("ctx-markieren"));
    await fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByTestId("ctx-loeschen"));
    await fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByTestId("ctx-gelesen"));
    await fireEvent.keyDown(menu, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(r);
    expect(api.setMessageFlag).not.toHaveBeenCalled();
  });

  it("Klick außerhalb schließt; Fehler des Servers: Anzeige bleibt ungelesen", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    await fireEvent.contextMenu(row("Erste"));
    await screen.findByRole("menu");
    await fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();

    vi.mocked(api.setMessageFlag).mockRejectedValueOnce("Server nicht erreichbar.");
    await fireEvent.contextMenu(row("Erste"));
    await fireEvent.click(await screen.findByTestId("ctx-gelesen"));
    expect(await screen.findByText(/Server nicht erreichbar/)).toBeTruthy();
    expect(row("Erste").querySelector(".dot")).toBeTruthy();
  });
});
