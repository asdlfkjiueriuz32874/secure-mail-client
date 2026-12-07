// Feature 39: gemeinsamer Posteingang aller Konten (Kontofarben, Filter,
// Aktionen je Konto), Favoriten-Ordner oberhalb der Konten (Rechtsklick,
// Sortieren per Tastatur) und Kontextmenü an Ordnern (Unterordner,
// Ordner abgleichen, alle als gelesen). Nur Beispieldaten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const konto = (id: string, name: string, email: string) => ({
  id, name, email, username: email, imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
});
const ordner = (acc: string) => [
  { id: acc === "a" ? 1 : 11, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 3, unread: acc === "a" ? 1 : 2 },
  { id: acc === "a" ? 3 : 13, name: "Trash", displayName: "Trash", delimiter: "/", specialUse: "trash", selectable: true, total: 0, unread: 0 },
  { id: acc === "a" ? 4 : 14, name: "Projekte", displayName: "Projekte", delimiter: "/", specialUse: null, selectable: true, total: 5, unread: acc === "a" ? 0 : 3 },
];
const zeile = (id: number, subject: string, accountId: string, folderId: number, seen: boolean, date: number) => ({
  id, subject, from: "Bob <bob@example.net>", date, seen, flagged: false, answered: false, hasAttachments: false,
  size: 10, state: "ok" as const, preview: "", encrypted: false, labels: [] as string[], accountId, folderId,
});
const gemeinsam = [
  zeile(21, "Firma neu", "b", 11, false, 300),
  zeile(10, "Privat neu", "a", 1, false, 200),
  zeile(22, "Firma alt", "b", 11, true, 100),
];

let konten = [konto("a", "Privat", "alice@example.org"), konto("b", "Firma", "alice@example.com")];
let auswahl: unknown = { accountId: "a", folderId: 1, messageId: null };
let favoriten: { accountId: string; folderId: number }[] = [];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => konten),
    listFolders: vi.fn(async (a: string) => ordner(a)),
    listMessages: vi.fn(async (a: string, f: number) => (f === 1 ? [zeile(10, "Privat neu", a, 1, false, 200)] : [])),
    listUnifiedInbox: vi.fn(async () => gemeinsam),
    favoritesGet: vi.fn(async () => favoriten),
    favoritesSet: vi.fn(async (l: { accountId: string; folderId: number }[]) => l),
    accountColorsGet: vi.fn(async () => ({ b: "red" })),
    accountColorSet: vi.fn(async (a: string, c: string | null) => (c ? { [a]: c } : {})),
    syncFolder: vi.fn(async () => ({ folders: 1, newMessages: 0, removed: 0, resetFolders: 0 })),
    markFolderRead: vi.fn(async () => 3),
    syncAccount: vi.fn(async () => ({ folders: 3, newMessages: 0, removed: 0, resetFolders: 0 })),
    createFolder: vi.fn(async () => 99),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => auswahl),
    uiSelectionSet: vi.fn(async () => {}),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "Firma neu", from: "Bob <bob@example.net>", to: "alice@example.com", cc: "", date: 300, text: "Hallo", truncated: false, fromHtml: false, hasHtml: false, attachments: [] },
    })),
    replyInfo: vi.fn(async () => ({ from: "Bob", to: [], cc: [], subject: "Firma neu", messageId: null, references: [], quote: "" })),
    setMessageFlag: vi.fn(async () => {}),
    deleteMessages: vi.fn(async () => "done"),
    moveMessages: vi.fn(async () => 1),
    accountSignatureGet: vi.fn(async () => ""),
    labelsList: vi.fn(async () => []),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

const row = (subject: string) => screen.getByText(subject).closest('[role="option"]') as HTMLElement;

beforeEach(() => {
  vi.clearAllMocks();
  konten = [konto("a", "Privat", "alice@example.org"), konto("b", "Firma", "alice@example.com")];
  auswahl = { accountId: "a", folderId: 1, messageId: null };
  favoriten = [];
});
afterEach(cleanup);

async function oeffneGemeinsam() {
  render(Mailbox);
  const alle = await screen.findByTestId("alle-posteingaenge");
  await waitFor(() => expect(alle.textContent).toContain("3")); // 1 + 2 ungelesen
  await fireEvent.click(alle);
  await screen.findByText("Firma neu");
}

describe("Gemeinsamer Posteingang", () => {
  it("zeigt alle Konten mit Kontofarbe, Summe und Filterchips", async () => {
    await oeffneGemeinsam();
    expect(api.listUnifiedInbox).toHaveBeenCalled();
    expect(screen.getByRole("heading", { name: "Alle Posteingänge" })).toBeTruthy();
    expect(screen.getByText("2 Konten · 3 ungelesen")).toBeTruthy();
    // Farbe nie allein: Kontoname je Zeile für Screenreader, Balken per CSS-Variable.
    expect(within(row("Firma neu")).getByTestId("zeile-konto").textContent).toBe("Konto Firma");
    expect(row("Firma neu").classList.contains("acct")).toBe(true);
    expect(row("Firma neu").style.getPropertyValue("--acc")).toBe("var(--cal-red)");
    expect(row("Privat neu").style.getPropertyValue("--acc")).toBe("var(--cal-green)");
    // Filter nach Konto und „Ungelesen“.
    const chips = screen.getAllByTestId("konto-chip");
    await fireEvent.click(chips.find((c) => c.textContent?.includes("Privat"))!);
    expect(screen.queryByText("Firma neu")).toBeNull();
    expect(screen.getByText("Privat neu")).toBeTruthy();
    await fireEvent.click(within(screen.getByTestId("konto-filter")).getByRole("button", { name: /^Alle/ }));
    await fireEvent.click(screen.getByTestId("nur-ungelesen"));
    expect(screen.queryByText("Firma alt")).toBeNull();
    expect(screen.getByText("Firma neu")).toBeTruthy();
    // Auswahl merkt sich die gemeinsame Ansicht.
    expect(api.uiSelectionSet).toHaveBeenLastCalledWith(expect.objectContaining({ unified: true }));
  });

  it("öffnet und beantwortet im Konto der Nachricht", async () => {
    await oeffneGemeinsam();
    await fireEvent.click(row("Firma neu"));
    await waitFor(() => expect(api.readMessage).toHaveBeenCalledWith("b", 21));
    const via = await screen.findByTestId("empfangen-ueber");
    expect(via.textContent).toContain("Firma");
    expect(via.textContent).toContain("alice@example.com");
    await fireEvent.click(screen.getByRole("button", { name: "Antworten" }));
    await waitFor(() => expect(api.replyInfo).toHaveBeenCalledWith("b", 21));
  });

  it("Aktionen für mehrere Nachrichten werden je Konto ausgeführt", async () => {
    await oeffneGemeinsam();
    await fireEvent.click(row("Firma neu"));
    await fireEvent.click(row("Firma alt"), { shiftKey: true });
    // Kontextmenü: gelesen, gruppiert nach Konto und Ordner.
    await fireEvent.contextMenu(row("Firma neu"));
    await fireEvent.click(await screen.findByTestId("ctx-gelesen"));
    await waitFor(() => expect(api.setMessageFlag).toHaveBeenCalledTimes(2));
    expect(api.setMessageFlag).toHaveBeenCalledWith("b", 11, [21, 22], "seen", true);
    expect(api.setMessageFlag).toHaveBeenCalledWith("a", 1, [10], "seen", true);
    // Verschieben über Kontogrenzen: abgelehnt, keine Serveraktion.
    expect(screen.queryByTestId("mehrere-verschieben")).toBeNull();
    // Löschen: je Konto in den Papierkorb.
    await fireEvent.click(screen.getByTestId("mehrere-loeschen"));
    await waitFor(() => expect(api.deleteMessages).toHaveBeenCalledTimes(2));
    expect(api.deleteMessages).toHaveBeenCalledWith("b", 11, [21, 22], false);
    expect(api.deleteMessages).toHaveBeenCalledWith("a", 1, [10], false);
    expect(api.moveMessages).not.toHaveBeenCalled();
  });

  it("Verschieben mehrerer Nachrichten nur innerhalb eines Kontos", async () => {
    await oeffneGemeinsam();
    await fireEvent.click(row("Firma neu"));
    await fireEvent.click(row("Firma alt"), { ctrlKey: true });
    const ziel = await screen.findByTestId("mehrere-verschieben");
    await fireEvent.change(ziel, { target: { value: "14" } });
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("b", 11, [21, 22], 14));
  });

  it("stellt die gemeinsame Ansicht nach dem Neustart wieder her", async () => {
    auswahl = { accountId: "b", folderId: 11, messageId: 22, unified: true };
    render(Mailbox);
    await screen.findByText("Firma alt");
    expect(api.listUnifiedInbox).toHaveBeenCalled();
    await waitFor(() => expect(api.readMessage).toHaveBeenCalledWith("b", 22));
  });

  it("mit nur einem Konto kein gemeinsamer Posteingang", async () => {
    konten = [konto("a", "Privat", "alice@example.org")];
    render(Mailbox);
    await screen.findByText("Privat neu");
    expect(screen.queryByTestId("alle-posteingaenge")).toBeNull();
    expect(screen.queryByTestId("favoriten")).toBeNull();
  });
});

describe("Favoriten und Ordner-Kontextmenü", () => {
  it("Rechtsklick fügt einen Ordner zu den Favoriten hinzu, Alt+↓ sortiert", async () => {
    favoriten = [{ accountId: "a", folderId: 4 }];
    render(Mailbox);
    await screen.findByText("Privat neu");
    const liste = within(screen.getByRole("list", { name: "Ordner von Firma" }));
    const projekte = liste.getByRole("button", { name: /^Projekte/ });
    await fireEvent.contextMenu(projekte);
    const menue = await screen.findByTestId("ordner-menue");
    expect(menue.getAttribute("role")).toBe("menu");
    await fireEvent.click(within(menue).getByTestId("ctx-favorit"));
    await waitFor(() => expect(api.favoritesSet).toHaveBeenLastCalledWith([{ accountId: "a", folderId: 4 }, { accountId: "b", folderId: 14 }]));
    const favs = await screen.findAllByTestId("favorit");
    expect(favs.map((f) => f.getAttribute("aria-label"))).toEqual(["Projekte, Konto Privat", "Projekte, Konto Firma, 3 ungelesen"]);
    // Stern am Ordner im Konto.
    expect(liste.getByRole("button", { name: /^Projekte/ }).querySelector(".favstar")).toBeTruthy();
    // Sortieren per Tastatur.
    favs[0]!.focus();
    await fireEvent.keyDown(favs[0]!, { key: "ArrowDown", altKey: true });
    expect(api.favoritesSet).toHaveBeenLastCalledWith([{ accountId: "b", folderId: 14 }, { accountId: "a", folderId: 4 }]);
    // Entfernen über das Kontextmenü am Favoriten.
    await fireEvent.contextMenu(screen.getAllByTestId("favorit")[0]!);
    const ctx = await screen.findByTestId("ctx-favorit");
    expect(ctx.textContent).toContain("Aus Favoriten entfernen");
    await fireEvent.click(ctx);
    await waitFor(() => expect(api.favoritesSet).toHaveBeenLastCalledWith([{ accountId: "a", folderId: 4 }]));
  });

  it("Kontextmenü: Unterordner, Ordner abgleichen, alle als gelesen – auch per Tastatur", async () => {
    render(Mailbox);
    await screen.findByText("Privat neu");
    const liste = within(screen.getByRole("list", { name: "Ordner von Firma" }));
    const projekte = liste.getByRole("button", { name: /^Projekte/ });
    projekte.focus();
    await fireEvent.keyDown(projekte, { key: "F10", shiftKey: true });
    let menue = await screen.findByTestId("ordner-menue");
    await waitFor(() => expect(document.activeElement?.getAttribute("role")).toBe("menuitem"));
    await fireEvent.keyDown(menue, { key: "Escape" });
    expect(screen.queryByTestId("ordner-menue")).toBeNull();
    expect(document.activeElement).toBe(projekte);

    await fireEvent.contextMenu(projekte);
    await fireEvent.click(await screen.findByTestId("ctx-abgleichen"));
    await waitFor(() => expect(api.syncFolder).toHaveBeenCalledWith("b", 14));

    await fireEvent.contextMenu(projekte);
    await fireEvent.click(await screen.findByTestId("ctx-alle-gelesen"));
    await waitFor(() => expect(api.markFolderRead).toHaveBeenCalledWith("b", 14));

    await fireEvent.contextMenu(projekte);
    await fireEvent.click(await screen.findByTestId("ctx-unterordner"));
    expect((screen.getByTestId("ordner-ober") as HTMLSelectElement).value).toBe("14");
    await fireEvent.input(screen.getByTestId("ordner-name"), { target: { value: "Kunde X" } });
    await fireEvent.submit(screen.getByTestId("ordner-name").closest("form")!);
    await waitFor(() => expect(api.createFolder).toHaveBeenCalledWith("b", 14, "Kunde X"));

    // „Alle als gelesen“ ohne ungelesene Nachrichten ist ausgegraut.
    const trash = liste.getByRole("button", { name: /^Trash|^Papierkorb/ });
    await fireEvent.contextMenu(trash);
    menue = await screen.findByTestId("ordner-menue");
    expect((within(menue).getByTestId("ctx-alle-gelesen") as HTMLButtonElement).disabled).toBe(true);
  });

  it("Kontextmenü an „Alle Posteingänge“: alle als gelesen für jedes Konto", async () => {
    render(Mailbox);
    const alle = await screen.findByTestId("alle-posteingaenge");
    await fireEvent.contextMenu(alle);
    await fireEvent.click(await screen.findByTestId("ctx-alle-gelesen"));
    await waitFor(() => expect(api.markFolderRead).toHaveBeenCalledTimes(2));
    expect(api.markFolderRead).toHaveBeenCalledWith("a", 1);
    expect(api.markFolderRead).toHaveBeenCalledWith("b", 11);
  });
});

describe("Kontofarbe in den Einstellungen", () => {
  it("Farbe wählen speichert sie für das Konto", async () => {
    const Accounts = (await import("./Accounts.svelte")).default;
    render(Accounts);
    await screen.findByRole("heading", { name: "Privat" });
    const hinweis = await screen.findByTestId("kontofarbe-hinweis");
    await waitFor(() => expect(hinweis.textContent).toContain("Automatisch: Grün"));
    const palette = screen.getByRole("radiogroup", { name: "Farbe für Privat" });
    await fireEvent.click(within(palette).getByLabelText("Lila"));
    await waitFor(() => expect(api.accountColorSet).toHaveBeenCalledWith("a", "purple"));
  });
});
