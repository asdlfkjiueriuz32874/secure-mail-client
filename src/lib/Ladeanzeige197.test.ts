// #197: Ladeanzeige für Nachrichtenliste und Nachricht. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 3, name: "Projekte", displayName: "Projekte", specialUse: null, selectable: true, total: 1, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
});
const ansicht = (subject: string) => ({
  state: "ok",
  view: { subject, from: "bob@example.org", to: "alice@example.org", cc: "", date: 0, text: "Hallo", truncated: false, fromHtml: false, hasHtml: false, attachments: [] },
  crypto: null,
  autocrypt: null,
});

/** Antworten, die der Test selbst freigibt. */
type Offen<T> = { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void };
function offen<T>(): Offen<T> {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((a, b) => ((resolve = a), (reject = b)));
  return { promise, resolve, reject };
}
let listen: Record<number, Offen<unknown[]>[]> = {};
let lesen: Offen<unknown>[] = [];
const naechsteListe = (f: number) => {
  const o = offen<unknown[]>();
  (listen[f] ??= []).push(o);
  return o.promise;
};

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
    listMessages: vi.fn((_a: string, f: number) => naechsteListe(f)),
    readMessage: vi.fn(() => {
      const o = offen<unknown>();
      lesen.push(o);
      return o.promise;
    }),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    onOutbox: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: 10 })),
    uiSelectionSet: vi.fn(async () => {}),
    listOutbox: vi.fn(async () => []),
    listDrafts: vi.fn(async () => []),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  listen = {};
  lesen = [];
});
afterEach(cleanup);

const liste = () => screen.getByRole("region", { name: "Nachrichten" });
const warte = async (f: () => unknown) => waitFor(() => expect(f()).toBeTruthy());

describe("#197 Ladeanzeige", () => {
  it("Start: Liste und Nachricht zeigen das Ladesymbol, danach den Inhalt", async () => {
    render(Mailbox);
    // Schon vor dem ersten Abruf: kein „Keine Nachrichten …“, keine leere Auswahl.
    expect(screen.getByTestId("liste-laedt").getAttribute("role")).toBe("status");
    expect(screen.queryByText("Keine Nachrichten in diesem Ordner.")).toBeNull();
    expect(screen.getByTestId("nachricht-laedt")).toBeTruthy();
    expect(screen.queryByText("Keine Nachricht ausgewählt.")).toBeNull();
    await warte(() => listen[1]?.length);
    expect(within(liste()).getByRole("listbox").getAttribute("aria-busy")).toBe("true");
    listen[1]![0]!.resolve([zeile(10, "Angebot")]);
    await warte(() => within(liste()).queryByText("Angebot"));
    expect(screen.queryByTestId("liste-laedt")).toBeNull();
    expect(within(liste()).getByRole("listbox").getAttribute("aria-busy")).toBeNull();
    // Die gemerkte Nachricht lädt noch.
    await warte(() => lesen.length);
    expect(screen.getByTestId("nachricht-laedt").textContent).toContain("Nachricht wird geladen");
    lesen[0]!.resolve(ansicht("Angebot"));
    await waitFor(() => expect(screen.queryByTestId("nachricht-laedt")).toBeNull());
  });

  it("Ordnerwechsel: keine Nachrichten des vorigen Ordners während des Ladens", async () => {
    render(Mailbox);
    await warte(() => listen[1]?.length);
    listen[1]![0]!.resolve([zeile(10, "Im Posteingang")]);
    await warte(() => within(liste()).queryByText("Im Posteingang"));
    await fireEvent.click(screen.getByRole("button", { name: /^Projekte/ }));
    await warte(() => listen[3]?.length);
    expect(within(liste()).queryByText("Im Posteingang")).toBeNull();
    expect(screen.getByTestId("liste-laedt")).toBeTruthy();
    expect(screen.queryByTestId("weitere-laden")).toBeNull();
    listen[3]![0]!.resolve([zeile(11, "Im Projekt")]);
    await warte(() => within(liste()).queryByText("Im Projekt"));
    expect(screen.queryByTestId("liste-laedt")).toBeNull();
  });

  it("Fehler beim Laden der Liste: Meldung statt endloser Ladeanzeige", async () => {
    render(Mailbox);
    await warte(() => listen[1]?.length);
    listen[1]![0]!.reject("Server nicht erreichbar.");
    await warte(() => screen.queryByText(/Server nicht erreichbar/));
    expect(screen.queryByTestId("liste-laedt")).toBeNull();
    expect(screen.getByText("Keine Nachrichten in diesem Ordner.")).toBeTruthy();
  });

  it("Fehler beim Laden der Nachricht: Hinweis und Erneut versuchen", async () => {
    render(Mailbox);
    await warte(() => listen[1]?.length);
    listen[1]![0]!.resolve([zeile(10, "Angebot")]);
    await warte(() => lesen.length);
    lesen[0]!.reject("Zeitüberschreitung.");
    const fehler = await screen.findByTestId("nachricht-fehler");
    expect(screen.queryByTestId("nachricht-laedt")).toBeNull();
    await fireEvent.click(within(fehler).getByRole("button", { name: "Erneut versuchen" }));
    expect(api.readMessage).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("nachricht-laedt")).toBeTruthy();
    lesen[1]!.resolve(ansicht("Angebot"));
    await waitFor(() => expect(screen.queryByTestId("nachricht-laedt")).toBeNull());
    expect(screen.queryByTestId("nachricht-fehler")).toBeNull();
  });

  it("Neuladen derselben Ansicht (Abgleich) zeigt keine Ladeanzeige", async () => {
    let sync: ((e: { accountId: string; state: string }) => void) | null = null;
    vi.mocked(api.onSync).mockImplementation(async (cb) => {
      sync = cb as never;
      return () => {};
    });
    render(Mailbox);
    await warte(() => listen[1]?.length);
    listen[1]![0]!.resolve([zeile(10, "Angebot")]);
    await warte(() => within(liste()).queryByText("Angebot"));
    await warte(() => sync);
    sync!({ accountId: "a", state: "done" });
    await warte(() => listen[1]!.length === 2);
    expect(screen.queryByTestId("liste-laedt")).toBeNull();
    expect(within(liste()).getByText("Angebot")).toBeTruthy();
    listen[1]![1]!.resolve([zeile(10, "Angebot")]);
  });
});
