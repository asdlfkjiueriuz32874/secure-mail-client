// Ordner anlegen (Seitenleiste) und Nachricht per Ziehen verschieben.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 4, name: "Projekte", displayName: "Projekte", delimiter: "/", specialUse: null, selectable: true, total: 0, unread: 0 },
];
const zeile = (id: number, subject: string) => ({
  id, subject, from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false,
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
    listMessages: vi.fn(async (_a: string, f: number) => (f === 1 ? [zeile(10, "Angebot"), zeile(11, "Rechnung")] : [])),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    createFolder: vi.fn(async () => 9),
    moveMessages: vi.fn(async () => 1),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => {
  vi.clearAllMocks();
});
afterEach(cleanup);

describe("Ordner anlegen", () => {
  it("unter dem gewählten Ordner, danach neu geladen", async () => {
    render(Mailbox);
    await screen.findByText("Angebot");
    await fireEvent.click(screen.getByRole("button", { name: "Neuer Ordner in Alice" }));
    const ober = screen.getByTestId("ordner-ober") as HTMLSelectElement;
    // Vorschlag: gewählter Ordner (Posteingang).
    expect(ober.value).toBe("1");
    await fireEvent.input(screen.getByTestId("ordner-name"), { target: { value: "Kunden" } });
    const vorher = vi.mocked(api.listFolders).mock.calls.length;
    await fireEvent.click(screen.getByRole("button", { name: "Anlegen" }));
    await waitFor(() => expect(api.createFolder).toHaveBeenCalledWith("a", 1, "Kunden"));
    await waitFor(() => expect(vi.mocked(api.listFolders).mock.calls.length).toBeGreaterThan(vorher));
    await waitFor(() => expect(screen.queryByTestId("ordner-name")).toBeNull());
  });

  it("oberste Ebene; Fehler vom Server bleibt im Formular sichtbar", async () => {
    vi.mocked(api.createFolder).mockRejectedValueOnce("Diesen Ordner gibt es schon.");
    render(Mailbox);
    await screen.findByText("Angebot");
    await fireEvent.click(screen.getByRole("button", { name: "Neuer Ordner in Alice" }));
    await fireEvent.change(screen.getByTestId("ordner-ober"), { target: { value: "" } });
    await fireEvent.input(screen.getByTestId("ordner-name"), { target: { value: "Projekte" } });
    await fireEvent.click(screen.getByRole("button", { name: "Anlegen" }));
    expect((await screen.findByRole("alert")).textContent).toContain("gibt es schon");
    expect(api.createFolder).toHaveBeenCalledWith("a", null, "Projekte");
    expect(screen.getByTestId("ordner-name")).toBeTruthy();
  });
});

describe("Ordnerbaum (Issue #79)", () => {
  it("Unterordner des Posteingangs stehen eingerückt direkt unter dem Posteingang", async () => {
    const vorher = ordner;
    const f = (id: number, name: string, specialUse: string | null = null) => ({
      id, name, displayName: name, delimiter: "/", specialUse, selectable: true, total: 0, unread: 0,
    });
    ordner = [
      f(1, "INBOX", "inbox"), f(2, "Archiv", "archive"), f(5, "Kunden"),
      f(6, "INBOX/Projekte"), f(7, "INBOX/Projekte/Müller"), f(8, "Archiv/2025"), f(9, "Kunden/Alt"),
    ];
    try {
      render(Mailbox);
      await screen.findByText("Angebot");
      const items = [...screen.getByRole("list", { name: "Ordner von Alice" }).querySelectorAll(".item")];
      // Ohne die lokalen Einträge (Entwürfe, Postausgang).
      const zeilen = items
        .map((el) => [el.querySelector(".lbl")?.textContent?.trim(), (el as HTMLElement).style.getPropertyValue("--depth")])
        .filter((z) => z[0] !== "Entwürfe (lokal)" && z[0] !== "Postausgang");
      expect(zeilen.map((z) => z[0])).toEqual(["Posteingang", "Projekte", "Müller", "Archiv", "2025", "Kunden", "Alt"]);
      expect(zeilen.map((z) => z[1])).toEqual(["0", "1", "2", "0", "1", "0", "1"]);
    } finally {
      ordner = vorher;
    }
  });
});

describe("Lokale Einträge nach dem Posteingang (Issue #87)", () => {
  it("Entwürfe (lokal) und Postausgang folgen erst nach den Unterordnern, auch zugeklappt", async () => {
    const vorher = ordner;
    const f = (id: number, name: string, specialUse: string | null = null) => ({
      id, name, displayName: name, delimiter: "/", specialUse, selectable: true, total: 0, unread: 0,
    });
    ordner = [f(1, "INBOX", "inbox"), f(2, "Gesendet", "sent"), f(6, "INBOX/Test"), f(7, "INBOX/Unternehmen")];
    try {
      render(Mailbox);
      await screen.findByText("Angebot");
      const zeilen = () =>
        [...screen.getByRole("list", { name: "Ordner von Alice" }).querySelectorAll(".item")].map((el) => [
          el.querySelector(".lbl")?.textContent?.trim(),
          (el as HTMLElement).style.getPropertyValue("--depth"),
        ]);
      expect(zeilen()).toEqual([
        ["Posteingang", "0"], ["Test", "1"], ["Unternehmen", "1"],
        ["Entwürfe (lokal)", "0"], ["Postausgang", "0"], ["Gesendet", "0"],
      ]);
      await fireEvent.click(screen.getByRole("button", { name: "Unterordner von Posteingang" }));
      expect(zeilen().map((z) => z[0])).toEqual(["Posteingang", "Entwürfe (lokal)", "Postausgang", "Gesendet"]);
    } finally {
      ordner = vorher;
    }
  });
});

// Ziehen mit Pointer-Ereignissen (HTML5-Drag-&-Drop kommt im Tauri-Fenster
// nicht an, weil Tauri Datei-Drops nativ abfängt; Issue #75).
describe("Ziehen auf einen Ordner", () => {
  let unter: Element | null = null;
  beforeEach(() => {
    unter = null;
    document.elementFromPoint = vi.fn(() => unter);
  });
  const ordnerZeile = (name: RegExp) => screen.getByRole("button", { name }).parentElement!;
  const zeigen = (el: Element, type: string, x: number, y: number) =>
    fireEvent(el, new PointerEvent(type, { bubbles: true, clientX: x, clientY: y, button: 0 }));

  async function ziehen(row: Element, ziel: Element | null, bis = 60) {
    await zeigen(row, "pointerdown", 10, 10);
    unter = ziel;
    await zeigen(window as unknown as Element, "pointermove", bis, bis);
  }

  it("verschiebt die Nachricht in den Zielordner, Ziel hervorgehoben", async () => {
    render(Mailbox);
    const row = (await screen.findByText("Angebot")).closest("[role=option]")!;
    const ziel = ordnerZeile(/^Projekte/);
    expect(ziel.getAttribute("data-drop-folder")).toBe("4");
    await ziehen(row, ziel);
    expect(screen.getByTestId("zieh-hinweis").textContent).toContain("Angebot");
    expect(ziel.classList.contains("droptarget")).toBe(true);
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    await fireEvent.click(row);
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("a", 1, [10], 4));
    expect(api.moveMessages).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("zieh-hinweis")).toBeNull();
  });

  it("beim Ziehen keine Textauswahl und Hand-Zeiger (Issue #87)", async () => {
    render(Mailbox);
    const row = (await screen.findByText("Angebot")).closest("[role=option]")!;
    await zeigen(row, "pointerdown", 10, 10);
    // Schon während des Drucks wird keine Auswahl begonnen.
    const sel = new Event("selectstart", { bubbles: true, cancelable: true });
    document.body.dispatchEvent(sel);
    expect(sel.defaultPrevented).toBe(true);
    unter = ordnerZeile(/^Projekte/);
    await zeigen(window as unknown as Element, "pointermove", 60, 60);
    expect(document.documentElement.classList.contains("msg-dragging")).toBe(true);
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    expect(document.documentElement.classList.contains("msg-dragging")).toBe(false);
    const danach = new Event("selectstart", { bubbles: true, cancelable: true });
    document.body.dispatchEvent(danach);
    expect(danach.defaultPrevented).toBe(false);
  });

  it("Mehrfachauswahl: alle markierten Nachrichten werden verschoben", async () => {
    render(Mailbox);
    const row = (t: string) => screen.getByText(t).closest("[role=option]")!;
    await screen.findByText("Rechnung");
    await fireEvent.click(row("Angebot"), { ctrlKey: true });
    await fireEvent.click(row("Rechnung"), { ctrlKey: true });
    await ziehen(row("Rechnung"), ordnerZeile(/^Projekte/));
    expect(screen.getByTestId("zieh-hinweis").textContent).toContain("2 Nachrichten");
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("a", 1, [10, 11], 4));
  });

  it("kleine Bewegung bleibt ein Klick; Esc bricht ab; eigener Ordner ist kein Ziel", async () => {
    render(Mailbox);
    const row = (await screen.findByText("Angebot")).closest("[role=option]")!;
    // Unter der Schwelle: kein Ziehen.
    await ziehen(row, ordnerZeile(/^Projekte/), 12);
    expect(screen.queryByTestId("zieh-hinweis")).toBeNull();
    await zeigen(window as unknown as Element, "pointerup", 12, 12);
    // Esc während des Ziehens.
    await ziehen(row, ordnerZeile(/^Projekte/));
    await fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("zieh-hinweis")).toBeNull();
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    // Posteingang (aktueller Ordner) bietet sich nicht als Ziel an.
    const inbox = ordnerZeile(/^(?:INBOX|Posteingang)/);
    expect(inbox.hasAttribute("data-drop-folder")).toBe(false);
    await ziehen(row, inbox);
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    // Ohne Ziel unter dem Zeiger.
    await ziehen(row, null);
    await zeigen(window as unknown as Element, "pointerup", 60, 60);
    await new Promise((r) => setTimeout(r, 20));
    expect(api.moveMessages).not.toHaveBeenCalled();
  });
});
