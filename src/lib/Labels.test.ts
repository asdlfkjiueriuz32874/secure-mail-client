// Labels: Anzeige in der Liste, setzen/anlegen an der Nachricht, verwalten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let zeilenLabels: string[] = ["Wichtig", "Kunde_M&APw-ller"];
const zeile = () => ({
  id: 10, subject: "Angebot", from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false, labels: zeilenLabels,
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
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
    ]),
    listMessages: vi.fn(async () => [zeile()]),
    readMessage: vi.fn(async () => ({
      state: "ok",
      view: { subject: "Angebot", from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, attachments: [] },
      crypto: null,
    })),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    markSeen: vi.fn(async () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    labelsList: vi.fn(async () => [{ name: "Wichtig", keyword: "Wichtig" }]),
    labelCreate: vi.fn(async (name: string) => ({ name, keyword: name })),
    labelRename: vi.fn(async (keyword: string, name: string) => ({ name, keyword })),
    labelDelete: vi.fn(async () => {}),
    setMessageLabel: vi.fn(async () => 1),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import LabelSettings from "./LabelSettings.svelte";
import { decodeMutf7, labelName } from "./format";

beforeEach(() => {
  vi.clearAllMocks();
  zeilenLabels = ["Wichtig", "Kunde_M&APw-ller"];
});
afterEach(cleanup);

describe("Labels", () => {
  it("Namen: bekannt oder aus dem Schlüsselwort", () => {
    expect(decodeMutf7("Entw&APw-rfe")).toBe("Entwürfe");
    expect(decodeMutf7("A&-B")).toBe("A&B");
    expect(labelName("Kunde_M&APw-ller", [])).toBe("Kunde Müller");
    expect(labelName("Wichtig", [{ name: "Sehr wichtig", keyword: "Wichtig" }])).toBe("Sehr wichtig");
  });

  it("Liste zeigt Labels; an der Nachricht umschalten und neu anlegen", async () => {
    render(Mailbox);
    const row = (await screen.findByText("Angebot")).closest("[role=option]") as HTMLElement;
    expect(within(row).getByText("Wichtig")).toBeTruthy();
    expect(within(row).getByText("Kunde Müller")).toBeTruthy();
    await fireEvent.click(row);
    await waitFor(() => expect((screen.getByTestId("labels") as HTMLButtonElement).disabled).toBe(false));
    await fireEvent.click(screen.getByTestId("labels"));
    const box = screen.getByRole("checkbox", { name: "Wichtig" }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    await fireEvent.click(box);
    await waitFor(() => expect(api.setMessageLabel).toHaveBeenCalledWith("a", 1, [10], "Wichtig", false));
    await fireEvent.input(screen.getByTestId("label-neu"), { target: { value: "Projekt" } });
    await fireEvent.click(screen.getByRole("button", { name: "Anlegen" }));
    await waitFor(() => expect(api.labelCreate).toHaveBeenCalledWith("Projekt"));
    await waitFor(() => expect(api.setMessageLabel).toHaveBeenCalledWith("a", 1, [10], "Projekt", true));
  });

  it("Verwalten: umbenennen und erst nach Bestätigung entfernen", async () => {
    render(LabelSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Umbenennen" }));
    await fireEvent.input(screen.getByTestId("label-name"), { target: { value: "Dringend" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.labelRename).toHaveBeenCalledWith("Wichtig", "Dringend"));
    await fireEvent.click(await screen.findByRole("button", { name: "Entfernen …" }));
    expect(api.labelDelete).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Wirklich entfernen" }));
    await waitFor(() => expect(api.labelDelete).toHaveBeenCalledWith("Wichtig"));
  });
});
