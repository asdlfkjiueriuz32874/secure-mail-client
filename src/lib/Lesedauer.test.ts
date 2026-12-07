// Gelesen-Markierung mit einstellbarer Verweildauer (1/2/3/5 s, Standard 3 s).
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [{ id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 2, unread: 2 }];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: false, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [
      { id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" },
    ]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async () => [zeile(10, "Erste"), zeile(11, "Zweite")]),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "X", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
    markRead: vi.fn(async () => ({ changed: true })),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
    readAfterGet: vi.fn(async () => 1),
    readAfterSet: vi.fn(async (s: number) => s),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import ReadSettings from "./ReadSettings.svelte";
import { readAfter } from "./readAfter.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  readAfter.seconds = 3;
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

async function fortschritt(ms: number) {
  await vi.advanceTimersByTimeAsync(ms);
  await tick();
}

describe("Verweildauer bis gelesen", () => {
  it("1 s eingestellt: markiert nach 1000 ms, nicht vorher", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    expect(readAfter.seconds).toBe(1);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(999);
    expect(api.markRead).not.toHaveBeenCalled();
    await fortschritt(1);
    expect(api.markRead).toHaveBeenCalledWith("a", 10);
  });

  it("schneller Wechsel unter 1 s markiert nichts", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(600);
    await fireEvent.click(screen.getByText("Zweite"));
    await fortschritt(999);
    expect(api.markRead).not.toHaveBeenCalled();
    await fortschritt(1);
    expect(api.markRead).toHaveBeenCalledTimes(1);
    expect(api.markRead).toHaveBeenCalledWith("a", 11);
  });

  it("Kern nicht erreichbar: Standard 3 s", async () => {
    vi.mocked(api.readAfterGet).mockRejectedValueOnce("Tresor gesperrt.");
    render(Mailbox);
    await screen.findByText("Erste");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(2999);
    expect(api.markRead).not.toHaveBeenCalled();
    await fortschritt(1);
    expect(api.markRead).toHaveBeenCalledWith("a", 10);
  });
});

describe("Einstellungen → Darstellung → Lesen", () => {
  it("Auswahl 1/2/3/5 s, speichert über den Kern", async () => {
    render(ReadSettings);
    const sel = (await screen.findByTestId("lesen-nach")) as HTMLSelectElement;
    await vi.waitFor(() => expect(sel.value).toBe("1"));
    expect([...sel.options].map((o) => o.value)).toEqual(["1", "2", "3", "5"]);
    expect(sel.options[2]!.textContent).toContain("Standard");
    await fireEvent.change(sel, { target: { value: "2" } });
    expect(api.readAfterSet).toHaveBeenCalledWith(2);
    await vi.waitFor(() => expect(readAfter.seconds).toBe(2));
  });

  it("Fehler beim Speichern: Meldung, Wert bleibt", async () => {
    vi.mocked(api.readAfterSet).mockRejectedValueOnce("Ungültige Eingabe: erlaubt sind 1, 2, 3 oder 5 Sekunden.");
    render(ReadSettings);
    const sel = (await screen.findByTestId("lesen-nach")) as HTMLSelectElement;
    await vi.waitFor(() => expect(readAfter.seconds).toBe(1));
    await fireEvent.change(sel, { target: { value: "5" } });
    expect((await screen.findByRole("alert")).textContent).toContain("erlaubt sind");
    expect(readAfter.seconds).toBe(1);
  });
});
