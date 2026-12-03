// Lokale Suche in der Oberfläche: Bereich, Treffer aus anderen Ordnern,
// Ausschnitte nur als Text, verschlüsselte Treffer ohne Inhalt.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const konto = (id: string, name: string) => ({
  id, name, email: `${id}@example.org`, username: `${id}@example.org`,
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
});
const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 2, name: "Archiv", displayName: "Archiv", delimiter: "/", specialUse: "archive", selectable: true, total: 1, unread: 0 },
];
const zeile = { seen: true, flagged: false, answered: false, hasAttachments: false, size: 10, state: "ok", date: null, preview: "" };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [konto("a", "Alice"), konto("b", "Bob")]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async () => [{ ...zeile, id: 10, subject: "Ordnerpost", from: "x@example.org" }]),
    searchMessages: vi.fn(async () => ({
      hits: [
        {
          ...zeile, id: 20, subject: "Angebot", from: "Carol <carol@example.org>",
          accountId: "a", folderId: 2, folder: "Archiv",
          snippet: "der \u0002Zeitplan\u0003 <b>steht</b>", encrypted: false,
        },
        {
          ...zeile, id: 21, subject: "[...]", from: "dave@example.org",
          accountId: "b", folderId: 1, folder: "INBOX", snippet: "", encrypted: true,
        },
      ],
      pending: 3,
    })),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "Angebot", from: "carol@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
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
  vi.mocked(api.searchMessages).mockClear();
  vi.mocked(api.readMessage).mockClear();
  vi.mocked(api.uiSelectionSet).mockClear();
  prefs.readerCollapsed = false;
});
afterEach(cleanup);

async function suchen(text: string) {
  render(Mailbox);
  await screen.findByText("Ordnerpost");
  await fireEvent.input(screen.getByTestId("suche"), { target: { value: text } });
  await waitFor(() => expect(api.searchMessages).toHaveBeenCalled());
}

describe("Lokale Suche", () => {
  it("sucht zuerst im gewählten Ordner, Bereich umschaltbar", async () => {
    await suchen("zeitplan");
    expect(api.searchMessages).toHaveBeenLastCalledWith("zeitplan", "a", 1);
    await fireEvent.click(screen.getByRole("radio", { name: "Dieses Konto" }));
    await waitFor(() => expect(api.searchMessages).toHaveBeenLastCalledWith("zeitplan", "a", null));
    await fireEvent.click(screen.getByRole("radio", { name: "Alle Konten" }));
    await waitFor(() => expect(api.searchMessages).toHaveBeenLastCalledWith("zeitplan", null, null));
    // Fundort mit Konto bei mehreren Konten.
    expect(await screen.findByText("Alice · Archiv")).toBeTruthy();
  });

  it("zeigt Fundstellen markiert und nur als Text", async () => {
    await suchen("zeitplan");
    const mark = await screen.findByText("Zeitplan");
    expect(mark.tagName).toBe("MARK");
    // HTML aus dem Ausschnitt wird nicht ausgeführt.
    expect(document.querySelector(".snip b")).toBeNull();
    expect(screen.getByText(/<b>steht<\/b>/)).toBeTruthy();
    expect(screen.getByRole("status").textContent).toContain("noch 3 Nachrichten");
  });

  it("verschlüsselte Treffer ohne Inhalt", async () => {
    await suchen("dave");
    expect(await screen.findByText(/nur Absender und Empfänger durchsucht/)).toBeTruthy();
  });

  it("öffnet Treffer aus anderem Ordner im richtigen Konto und merkt den Fundort", async () => {
    await suchen("zeitplan");
    await fireEvent.click(await screen.findByText("Angebot", { selector: ".subj-text" }));
    await waitFor(() => expect(api.readMessage).toHaveBeenCalledWith("a", 20));
    expect(api.uiSelectionSet).toHaveBeenLastCalledWith({ accountId: "a", folderId: 2, messageId: 20 });
  });

  it("Esc leert die Suche und zeigt wieder den Ordner", async () => {
    await suchen("zeitplan");
    await screen.findByText("Zeitplan");
    await fireEvent.keyDown(screen.getByTestId("suche"), { key: "Escape" });
    expect(await screen.findByText("Ordnerpost")).toBeTruthy();
    expect(screen.queryByRole("radiogroup", { name: "Suchbereich" })).toBeNull();
  });
});
