// #178: Nach einer Sperre erscheint keine Nachrichtenansicht aus einem
// Auftrag, der vor der Sperre gestartet wurde (Antwort kommt erst danach).
// Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LockReason, ReadResult } from "./api";

let lockCb: ((r: LockReason) => void) | null = null;
let antworten: ((r: ReadResult) => void) | null = null;
let entsperrt = true;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized: true, unlocked: entsperrt, autoLockMinutes: 15 })),
    onLocked: vi.fn(async (cb: (r: LockReason) => void) => {
      lockCb = cb;
      return () => {};
    }),
    onRelayWipe: vi.fn(async () => () => {}),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    listAccounts: vi.fn(async () => [
      {
        id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org",
        imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
        smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
      },
    ]),
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 1 },
    ]),
    listMessages: vi.fn(async () => [
      {
        id: 10, subject: "Verschlüsselt", from: "bob@example.org", date: null, seen: true, flagged: false,
        answered: false, hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: true,
      },
    ]),
    readMessage: vi.fn(() => new Promise<ReadResult>((res) => (antworten = res))),
    messageReactions: vi.fn(async () => null),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
    mailtoTake: vi.fn(async () => null),
    onMailto: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import App from "../App.svelte";

afterEach(cleanup);

describe("#178 späte Antwort nach Sperre", () => {
  it("zeigt keinen Klartext aus dem alten Auftrag", async () => {
    render(App);
    await fireEvent.click(await screen.findByText("Verschlüsselt"));
    await waitFor(() => expect(api.readMessage).toHaveBeenCalled());
    expect(lockCb).not.toBeNull();
    // Sperre, während die Entschlüsselung noch läuft.
    entsperrt = false;
    lockCb!("manual" as LockReason);
    expect(await screen.findByRole("heading", { name: "Gesperrt" })).toBeTruthy();
    // Die Antwort des alten Auftrags kommt erst danach.
    antworten!({
      state: "ok",
      view: {
        subject: "Verschlüsselt", from: "bob@example.org", to: "alice@example.org", cc: "", date: null,
        text: "GEHEIMER-KLARTEXT-178", truncated: false, fromHtml: false, attachments: [],
      },
      crypto: null,
      autocrypt: null,
    } as unknown as ReadResult);
    await tick();
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText(/GEHEIMER-KLARTEXT-178/)).toBeNull();
    expect(screen.getByRole("heading", { name: "Gesperrt" })).toBeTruthy();
  });
});
