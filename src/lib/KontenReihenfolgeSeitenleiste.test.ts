// #150: Die Seitenleiste übernimmt eine geänderte Kontenreihenfolge, ohne
// neu zu starten.
import { cleanup, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const konto = (id: string, name: string) => ({
  id, name, email: `${id}@example.org`, username: `${id}@example.org`,
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
});
let liste = [konto("a", "Anna"), konto("b", "Bert")];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => liste),
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 0, unread: 0 },
    ]),
    listMessages: vi.fn(async () => []),
    mailSyncInfo: vi.fn(async () => []),
    onSync: vi.fn(async () => () => {}),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    favoritesGet: vi.fn(async () => []),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

afterEach(cleanup);

const reihenfolge = () =>
  [...document.querySelectorAll<HTMLElement>('[aria-label^="Ordner von "]')].map((e) => e.getAttribute("aria-label"));

describe("Seitenleiste folgt der Kontenreihenfolge (#150)", () => {
  it("Ereignis lädt die Konten neu", async () => {
    render(Mailbox);
    await waitFor(() => expect(reihenfolge()).toEqual(["Ordner von Anna", "Ordner von Bert"]));
    liste = [liste[1]!, liste[0]!];
    window.dispatchEvent(new Event(api.ACCOUNTS_CHANGED));
    await waitFor(() => expect(reihenfolge()).toEqual(["Ordner von Bert", "Ordner von Anna"]));
  });
});
