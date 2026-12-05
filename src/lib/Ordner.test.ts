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
    listMessages: vi.fn(async (_a: string, f: number) => (f === 1 ? [zeile(10, "Angebot")] : [])),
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

describe("Ziehen auf einen Ordner", () => {
  function dt(id: string) {
    const data: Record<string, string> = { "application/x-smc-message": id };
    return { types: Object.keys(data), getData: (t: string) => data[t] ?? "", setData: () => {}, dropEffect: "", effectAllowed: "" };
  }

  it("verschiebt die Nachricht in den Zielordner", async () => {
    render(Mailbox);
    const row = (await screen.findByText("Angebot")).closest("[role=option]")!;
    expect(row.getAttribute("draggable")).toBe("true");
    const ziel = screen.getByRole("button", { name: /^Projekte/ }).parentElement!;
    await fireEvent.dragOver(ziel, { dataTransfer: dt("10") });
    await fireEvent.drop(ziel, { dataTransfer: dt("10") });
    await waitFor(() => expect(api.moveMessages).toHaveBeenCalledWith("a", 1, [10], 4));
  });

  it("unbekannte Nachricht oder gleicher Ordner: nichts passiert", async () => {
    render(Mailbox);
    await screen.findByText("Angebot");
    const ziel = screen.getByRole("button", { name: /^Projekte/ }).parentElement!;
    await fireEvent.drop(ziel, { dataTransfer: dt("999") });
    const inbox = screen.getByRole("button", { name: /^(?:INBOX|Posteingang)/ }).parentElement!;
    await fireEvent.drop(inbox, { dataTransfer: dt("10") });
    await new Promise((r) => setTimeout(r, 20));
    expect(api.moveMessages).not.toHaveBeenCalled();
  });
});
