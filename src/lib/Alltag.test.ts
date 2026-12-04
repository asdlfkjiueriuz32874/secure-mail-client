// Alltag: gelesen nach 3 s, Suchfeld (Strg/⌘ + F, Esc), Einstellungen oben,
// Passworteingabe bei verweigertem Schlüsselbund, Abgleich nach Ordnerwechsel.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 2, unread: 2 },
  { id: 3, name: "Gesendet", displayName: "Gesendet", specialUse: "sent", selectable: true, total: 0, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: false, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
});
let syncCb: ((e: { accountId: string; state: string; message: string | null }) => void) | null = null;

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
    listMessages: vi.fn(async () => [zeile(10, "Erste"), zeile(11, "Zweite")]),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "X", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
    markRead: vi.fn(async () => ({ changed: true })),
    mailSyncInfo: vi.fn(async () => [{ accountId: "a", syncMinutes: 1, lastSync: 1_796_000_000 }]),
    syncSoon: vi.fn(async () => {}),
    syncAccount: vi.fn(async () => ({})),
    accountPassword: vi.fn(async () => {}),
    onSync: vi.fn(async (cb: typeof syncCb) => {
      syncCb = cb;
      return () => {};
    }),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import { prefs } from "./prefs.svelte";

beforeEach(() => {
  vi.mocked(api.markRead).mockClear();
  vi.mocked(api.syncSoon).mockClear();
  vi.mocked(api.accountPassword).mockClear();
  vi.mocked(api.syncAccount).mockClear();
  prefs.readerCollapsed = false;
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

describe("Gelesen nach Verweildauer", () => {
  it("markiert nach 3 s, nicht beim schnellen Wechsel", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(1500);
    // Wechsel vor Ablauf: erste wird nicht markiert.
    await fireEvent.click(screen.getByText("Zweite"));
    await fortschritt(2999);
    expect(api.markRead).not.toHaveBeenCalled();
    await fortschritt(1);
    expect(api.markRead).toHaveBeenCalledTimes(1);
    expect(api.markRead).toHaveBeenCalledWith("a", 11);
    await fortschritt(0);
    // Punkt verschwindet: Zeile gilt als gelesen.
    const row = screen.getByText("Zweite").closest('[role="option"]')!;
    expect(row.querySelector(".dot")).toBeNull();
  });

  it("ohne Fensterfokus pausiert", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(1000);
    window.dispatchEvent(new Event("blur"));
    await fortschritt(10_000);
    expect(api.markRead).not.toHaveBeenCalled();
    window.dispatchEvent(new Event("focus"));
    await fortschritt(2000);
    expect(api.markRead).toHaveBeenCalledWith("a", 10);
  });

  it("eingeklappter Lesebereich: keine Markierung", async () => {
    prefs.readerCollapsed = true;
    render(Mailbox);
    await screen.findByText("Erste");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await fireEvent.click(screen.getByText("Erste"));
    await fortschritt(5000);
    expect(api.markRead).not.toHaveBeenCalled();
  });
});

describe("Suchfeld und Einstellungen", () => {
  it("Strg/⌘ + F fokussiert, Esc leert und gibt den Fokus zurück", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    const input = screen.getByTestId("suche") as HTMLInputElement;
    expect(screen.getByRole("search", { name: "Nachrichten durchsuchen" })).toBeTruthy();
    await fireEvent.keyDown(window, { key: "f", ctrlKey: true });
    expect(document.activeElement).toBe(input);
    await fireEvent.input(input, { target: { value: "abc" } });
    await fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(input.value).toBe(""));
    await waitFor(() => expect(document.activeElement?.getAttribute("role")).toBe("option"));
  });

  it("Zahnrad oben in der Seitenleiste öffnet die Einstellungen", async () => {
    const onsettings = vi.fn();
    render(Mailbox, { onsettings });
    await fireEvent.click(await screen.findByTestId("einstellungen-oben"));
    expect(onsettings).toHaveBeenCalledOnce();
    expect(screen.getByTestId("einstellungen-oben").getAttribute("aria-label")).toBe("Einstellungen öffnen");
  });

  it("zeigt den letzten Abgleich, Gesendet öffnen gleicht ab", async () => {
    render(Mailbox);
    expect(await screen.findByTestId("zuletzt")).toBeTruthy();
    await fireEvent.click(await screen.findByText("Gesendet"));
    await waitFor(() => expect(api.syncSoon).toHaveBeenCalledWith("a"));
  });
});

describe("Passwort bei verweigertem Schlüsselbund", () => {
  it("Abgleichfehler öffnet die Eingabe, danach erneuter Abgleich", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    syncCb?.({ accountId: "a", state: "error", message: "Schlüsselbund des Systems nicht verfügbar." });
    const pw = (await screen.findByTestId("pw-eingabe")) as HTMLInputElement;
    expect((screen.getByTestId("pw-merken") as HTMLInputElement).checked).toBe(true);
    const geheim = crypto.randomUUID();
    await fireEvent.input(pw, { target: { value: geheim } });
    await fireEvent.submit(pw.closest("form")!);
    await waitFor(() => expect(api.accountPassword).toHaveBeenCalledWith("a", geheim, true));
    await waitFor(() => expect(api.syncAccount).toHaveBeenCalledWith("a"));
    expect(screen.queryByTestId("pw-eingabe")).toBeNull();
  });

  it("Abbrechen schließt ohne zu speichern", async () => {
    render(Mailbox);
    await screen.findByText("Erste");
    syncCb?.({ accountId: "a", state: "error", message: "Kein Passwort für dieses Konto hinterlegt." });
    await screen.findByTestId("pw-eingabe");
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.queryByTestId("pw-eingabe")).toBeNull();
    expect(api.accountPassword).not.toHaveBeenCalled();
  });
});
