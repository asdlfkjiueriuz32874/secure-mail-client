// Löschen: normal in den Papierkorb; im Papierkorb nur nach Bestätigung endgültig.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 2, name: "Papierkorb", displayName: "Papierkorb", specialUse: "trash", selectable: true, total: 1, unread: 0 },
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
    listMessages: vi.fn(async () => [
      { id: 10, subject: "Hallo", from: "bob@example.org", date: null, seen: true, flagged: false, answered: false, hasAttachments: false, size: 10, state: "ok" },
    ]),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "Hallo", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
    deleteMessages: vi.fn(async () => ({ kind: "movedToTrash", count: 1 })),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import { prefs } from "./prefs.svelte";

beforeEach(() => {
  vi.mocked(api.deleteMessages).mockClear();
  vi.mocked(api.uiPreferencesSet).mockClear();
  vi.mocked(api.readMessage).mockClear();
  prefs.readerCollapsed = false;
});
afterEach(cleanup);

async function nachrichtOeffnen() {
  await fireEvent.click(await screen.findByText("Hallo"));
  return (await screen.findByTestId("loeschen")) as HTMLButtonElement;
}

describe("Mailbox löschen", () => {
  it("verschiebt ohne Rückfrage in den Papierkorb", async () => {
    render(Mailbox);
    const knopf = await nachrichtOeffnen();
    expect(knopf.textContent).toContain("In den Papierkorb");
    await fireEvent.click(knopf);
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 1, [10], false));
    await waitFor(() => expect(screen.queryByText("Hallo")).toBeNull());
  });

  it("im Papierkorb endgültig nur nach Bestätigung", async () => {
    render(Mailbox);
    await fireEvent.click(await screen.findByText("Papierkorb"));
    const knopf = await nachrichtOeffnen();
    expect(knopf.textContent).toContain("Endgültig löschen");
    await fireEvent.click(knopf);
    expect(api.deleteMessages).not.toHaveBeenCalled();
    expect(screen.getByTestId("loeschen-hinweis").textContent).toContain("unwiderruflich");
    await fireEvent.click(screen.getByTestId("loeschen"));
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledWith("a", 2, [10], true));
  });
});

describe("Mailbox Lesebereich", () => {
  it("einklappen per Knopf und Kürzel; Auswahl bleibt erhalten und wird gespeichert", async () => {
    render(Mailbox);
    await nachrichtOeffnen();
    expect(api.uiSelectionSet).toHaveBeenLastCalledWith({ accountId: "a", folderId: 1, messageId: 10 });
    const knopf = screen.getByTestId("lesebereich-umschalten");
    expect(knopf.getAttribute("aria-pressed")).toBe("true");
    await fireEvent.click(knopf);
    // Eingeklappt: nur Seitenleiste und Liste, Lesebereich weg, Zustand gespeichert.
    expect(screen.queryByRole("region", { name: "Lesebereich" })).toBeNull();
    expect(screen.queryByRole("separator")).toBeNull();
    expect(api.uiPreferencesSet).toHaveBeenLastCalledWith(expect.objectContaining({ readerCollapsed: true }));
    const option = screen.getByRole("option", { selected: true });
    expect(option.textContent).toContain("Hallo");
    // Kürzel blendet wieder ein, dieselbe Nachricht ist offen.
    await fireEvent.keyDown(window, { key: "M", ctrlKey: true, shiftKey: true });
    expect(screen.getByRole("region", { name: "Lesebereich" })).toBeTruthy();
    expect(await screen.findByRole("heading", { name: "Hallo" })).toBeTruthy();
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("Hallo");
    expect(api.uiPreferencesSet).toHaveBeenLastCalledWith(expect.objectContaining({ readerCollapsed: false }));
  });

  it("Ordner-Liste mit Vorschau und Trenngriff mit Wert", async () => {
    render(Mailbox);
    await screen.findByText("Hallo");
    const sep = screen.getByRole("separator", { name: "Breite der Nachrichtenliste" });
    expect(sep.getAttribute("aria-valuenow")).toBe(String(prefs.listWidth));
    await fireEvent.keyDown(sep, { key: "ArrowRight" });
    expect(sep.getAttribute("aria-valuenow")).toBe(String(Math.min(600, prefs.listWidth)));
  });
});
