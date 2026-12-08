// #137: Ordner per Kontextmenü umbenennen und löschen. Spezialordner und
// Ordner mit Unterordnern sind ausgegraut; Löschen nur nach Abfrage mit der
// Nachrichtenzahl des Servers.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const basis = () => [
  { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 2, name: "Gesendet", displayName: "Gesendet", delimiter: "/", specialUse: "sent", selectable: true, total: 0, unread: 0 },
  { id: 4, name: "INBOX/Projekte", displayName: "INBOX/Projekte", delimiter: "/", specialUse: null, selectable: true, total: 2, unread: 0 },
  { id: 5, name: "INBOX/Projekte/Kunde", displayName: "INBOX/Projekte/Kunde", delimiter: "/", specialUse: null, selectable: true, total: 3, unread: 0 },
];
let ordner = basis();
let zaehlung = 3;
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false, labels: [],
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
    listMessages: vi.fn(async (_a: string, f: number) => (f === 5 ? [zeile(10, "Angebot Kunde")] : [zeile(11, "Hallo")])),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 5, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    favoritesGet: vi.fn(async () => []),
    renameFolder: vi.fn(async () => {}),
    folderDeleteCheck: vi.fn(async () => zaehlung),
    deleteFolder: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  ordner = basis();
  zaehlung = 3;
});
afterEach(cleanup);

const liste = () => within(screen.getByRole("list", { name: "Ordner von Alice" }));
async function menue(name: RegExp) {
  await fireEvent.contextMenu(liste().getByRole("button", { name }));
  return within(await screen.findByTestId("ordner-menue"));
}

describe("Ordner umbenennen und löschen (#137)", () => {
  it("Spezialordner und Ordner mit Unterordnern sind ausgegraut", async () => {
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    let m = await menue(/^Gesendet/);
    expect(m.getByTestId("ctx-umbenennen").getAttribute("aria-disabled")).toBe("true");
    expect(m.getByTestId("ctx-loeschen").getAttribute("aria-disabled")).toBe("true");
    expect(m.getByTestId("ctx-loeschen").textContent).toContain("Spezialordner");
    await fireEvent.click(m.getByTestId("ctx-loeschen"));
    expect(screen.queryByTestId("ordner-loeschen")).toBeNull();
    expect(api.folderDeleteCheck).not.toHaveBeenCalled();
    await fireEvent.keyDown(screen.getByTestId("ordner-menue"), { key: "Escape" });

    m = await menue(/^Projekte/);
    expect(m.getByTestId("ctx-umbenennen").getAttribute("aria-disabled")).toBeNull();
    expect(m.getByTestId("ctx-loeschen").getAttribute("aria-disabled")).toBe("true");
    expect(m.getByTestId("ctx-loeschen").textContent).toContain("hat Unterordner");
  });

  it("umbenennen: Name vorbelegt, Hinweis auf Unterordner, danach neu geladen", async () => {
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    const m = await menue(/^Projekte/);
    await fireEvent.click(m.getByTestId("ctx-umbenennen"));
    const name = (await screen.findByTestId("umbenennen-name")) as HTMLInputElement;
    expect(name.value).toBe("Projekte");
    expect(screen.getByTestId("ordner-umbenennen").textContent).toContain("Unterordner werden mit umbenannt");
    await fireEvent.input(name, { target: { value: "Aufträge" } });
    const vorher = vi.mocked(api.listFolders).mock.calls.length;
    await fireEvent.click(screen.getByTestId("umbenennen-ok"));
    await waitFor(() => expect(api.renameFolder).toHaveBeenCalledWith("a", 4, "Aufträge"));
    await waitFor(() => expect(vi.mocked(api.listFolders).mock.calls.length).toBeGreaterThan(vorher));
    await waitFor(() => expect(screen.queryByTestId("ordner-umbenennen")).toBeNull());
  });

  it("umbenennen: Fehler des Servers bleibt sichtbar, Esc bricht ab", async () => {
    vi.mocked(api.renameFolder).mockRejectedValueOnce("Diesen Ordner gibt es schon");
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    await fireEvent.click((await menue(/^Kunde/)).getByTestId("ctx-umbenennen"));
    await fireEvent.click(await screen.findByTestId("umbenennen-ok"));
    expect((await screen.findByRole("alert")).textContent).toContain("gibt es schon");
    await fireEvent.keyDown(screen.getByTestId("umbenennen-name"), { key: "Escape" });
    expect(screen.queryByTestId("ordner-umbenennen")).toBeNull();
  });

  it("löschen: Abfrage mit Nachrichtenzahl, Bestätigung übergibt sie, Auswahl springt zum Posteingang", async () => {
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    await fireEvent.click((await menue(/^Kunde/)).getByTestId("ctx-loeschen"));
    await waitFor(() => expect(api.folderDeleteCheck).toHaveBeenCalledWith("a", 5));
    const box = await screen.findByTestId("ordner-loeschen");
    expect(box.getAttribute("role")).toBe("alertdialog");
    await waitFor(() => expect(box.textContent).toContain("3 Nachrichten"));
    expect(box.textContent).toContain("endgültig");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("loeschen-ok")));
    ordner = basis().filter((f) => f.id !== 5);
    await fireEvent.click(screen.getByTestId("loeschen-ok"));
    await waitFor(() => expect(api.deleteFolder).toHaveBeenCalledWith("a", 5, 3));
    await waitFor(() => expect(screen.queryByTestId("ordner-loeschen")).toBeNull());
    await waitFor(() => expect(api.listMessages).toHaveBeenLastCalledWith("a", 1));
  });

  it("löschen: Abbrechen und Esc löschen nichts", async () => {
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    await fireEvent.click((await menue(/^Kunde/)).getByTestId("ctx-loeschen"));
    await screen.findByTestId("ordner-loeschen");
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.queryByTestId("ordner-loeschen")).toBeNull();
    await fireEvent.click((await menue(/^Kunde/)).getByTestId("ctx-loeschen"));
    await fireEvent.keyDown(await screen.findByTestId("ordner-loeschen"), { key: "Escape" });
    expect(screen.queryByTestId("ordner-loeschen")).toBeNull();
    expect(api.deleteFolder).not.toHaveBeenCalled();
  });

  it("löschen: geänderte Zahl auf dem Server zeigt den Fehler, Ordner bleibt", async () => {
    vi.mocked(api.deleteFolder).mockRejectedValueOnce("Die Zahl der Nachrichten im Ordner hat sich geändert. Bitte erneut bestätigen.");
    render(Mailbox);
    await screen.findByText("Angebot Kunde");
    await fireEvent.click((await menue(/^Kunde/)).getByTestId("ctx-loeschen"));
    const box = await screen.findByTestId("ordner-loeschen");
    await waitFor(() => expect(box.textContent).toContain("3 Nachrichten"));
    await fireEvent.click(screen.getByTestId("loeschen-ok"));
    expect((await within(box).findByRole("alert")).textContent).toContain("hat sich geändert");
    expect(liste().getByRole("button", { name: /^Kunde/ })).toBeTruthy();
  });
});
