// #148: Nachrichtenliste lädt zuerst 200, beim Scrollen je 20 weitere;
// Neuladen behält die Anzahl, Ordnerwechsel beginnt wieder bei 200.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SyncEvent } from "./api";

const GESAMT = 230;
const zeile = (id: number) => ({
  id, subject: `Nachricht ${id}`, from: "bob@example.org", date: 1_800_000_000 - id, seen: true, flagged: false,
  answered: false, hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false, labels: [],
});
let syncCb: ((e: SyncEvent) => void) | null = null;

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
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: GESAMT, unread: 0 },
      { id: 2, name: "Archiv", displayName: "Archiv", delimiter: "/", specialUse: null, selectable: true, total: GESAMT, unread: 0 },
    ]),
    listMessages: vi.fn(async (_a: string, f: number, offset = 0, limit = 200) => {
      const all = Array.from({ length: GESAMT }, (_, i) => zeile(f * 1000 + i + 1));
      return all.slice(offset, offset + limit);
    }),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async (cb: (e: SyncEvent) => void) => {
      syncCb = cb;
      return () => {};
    }),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    favoritesGet: vi.fn(async () => []),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  syncCb = null;
});
afterEach(cleanup);

const zeilen = () => document.querySelectorAll('[role="option"][data-id]').length;
const liste = () => document.querySelector<HTMLElement>("ul.rows")!;
const aufrufe = () => vi.mocked(api.listMessages).mock.calls.map((c) => [c[1], c[2] ?? 0, c[3] ?? 200]);

describe("Nachrichtenliste nachladen (#148)", () => {
  it("200 zuerst, beim Scrollen je 20, am Ende kein Knopf mehr", async () => {
    render(Mailbox);
    await screen.findByText("Nachricht 1001");
    expect(zeilen()).toBe(200);
    expect(aufrufe()).toEqual([[1, 0, 200]]);
    expect(screen.getByTestId("weitere-laden")).toBeTruthy();
    await fireEvent.scroll(liste());
    await waitFor(() => expect(zeilen()).toBe(220));
    expect(aufrufe()).toContainEqual([1, 200, 20]);
    // Knopf (Tastatur, Screenreader) lädt den Rest; danach nichts mehr.
    await fireEvent.click(within(screen.getByTestId("weitere-laden")).getByRole("button"));
    await waitFor(() => expect(zeilen()).toBe(230));
    expect(aufrufe()).toContainEqual([1, 220, 20]);
    expect(screen.queryByTestId("weitere-laden")).toBeNull();
    const n = aufrufe().length;
    await fireEvent.scroll(liste());
    expect(aufrufe().length).toBe(n);
  });

  it("Neuladen nach dem Abgleich behält die geladene Anzahl", async () => {
    render(Mailbox);
    await screen.findByText("Nachricht 1001");
    await fireEvent.scroll(liste());
    await waitFor(() => expect(zeilen()).toBe(220));
    await waitFor(() => expect(syncCb).not.toBeNull());
    syncCb!({ accountId: "a", state: "done", message: null, report: null } as unknown as SyncEvent);
    await waitFor(() => expect(aufrufe()).toContainEqual([1, 0, 220]));
    expect(zeilen()).toBe(220);
  });

  it("Pfeil nach unten auf der letzten Zeile lädt nach", async () => {
    render(Mailbox);
    await screen.findByText("Nachricht 1001");
    const letzte = document.querySelector<HTMLElement>('[role="option"][data-id="1200"]')!;
    await fireEvent.click(letzte);
    await fireEvent.keyDown(liste(), { key: "ArrowDown" });
    await waitFor(() => expect(aufrufe()).toContainEqual([1, 200, 20]));
  });

  it("Ordnerwechsel beginnt wieder bei 200", async () => {
    render(Mailbox);
    await screen.findByText("Nachricht 1001");
    await fireEvent.scroll(liste());
    await waitFor(() => expect(zeilen()).toBe(220));
    const ordner = within(screen.getByRole("list", { name: "Ordner von Alice" }));
    await fireEvent.click(ordner.getByRole("button", { name: /^Archiv/ }));
    await screen.findByText("Nachricht 2001");
    expect(aufrufe()).toContainEqual([2, 0, 200]);
    expect(zeilen()).toBe(200);
  });
});
