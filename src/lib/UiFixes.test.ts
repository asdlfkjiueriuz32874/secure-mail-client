// Etappe 13: Navigation nach dem Versand (Erfolg: Posteingang, Fokus auf
// der Liste; Fehler: Schreibfenster bleibt mit Meldung) und Zahnrad-Knopf.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [
  { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
  { id: 3, name: "Gesendet", displayName: "Gesendet", specialUse: "sent", selectable: true, total: 0, unread: 0 },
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
    listMessages: vi.fn(async (_a: string, f: number) => (f === 1 ? [zeile(10, "Im Posteingang")] : [zeile(20, "Gesendete")])),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 3, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [{ email: "bob@example.org", fingerprint: null, problem: "missing" }] })),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    saveDraft: vi.fn(async () => 5),
    sendMessage: vi.fn(async () => 1),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

async function schreiben() {
  render(Mailbox);
  await screen.findByText("Gesendete");
  await fireEvent.click(screen.getByRole("button", { name: "Neue Nachricht" }));
  await fireEvent.input(await screen.findByLabelText("An"), { target: { value: "bob@example.org" } });
  await fireEvent.click(screen.getByTestId("nur-text"));
  await fireEvent.input(screen.getByLabelText("Text"), { target: { value: "Hallo" } });
  const send = () => screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;
  await waitFor(() => expect(send().disabled).toBe(false));
  return send;
}

describe("Nach dem Versand", () => {
  it("Erfolg: Posteingang gewählt, Fokus auf der Liste, nicht Postausgang", async () => {
    const send = await schreiben();
    await fireEvent.click(send());
    await waitFor(() => expect(screen.getByText("Im Posteingang")).toBeTruthy());
    expect(api.listMessages).toHaveBeenLastCalledWith("a", 1);
    expect(screen.queryByRole("heading", { name: "Postausgang" })).toBeNull();
    await waitFor(() => {
      expect(document.activeElement?.getAttribute("role")).toBe("option");
      expect(document.activeElement?.textContent).toContain("Im Posteingang");
    });
  });

  it("Fehler: Schreibfenster bleibt offen, Meldung, kein Ordnerwechsel", async () => {
    vi.mocked(api.sendMessage).mockRejectedValueOnce("Empfängeradresse ist ungültig");
    const send = await schreiben();
    const vorher = vi.mocked(api.listMessages).mock.calls.length;
    await fireEvent.click(send());
    expect((await screen.findByRole("alert")).textContent).toContain("Empfängeradresse ist ungültig");
    expect(screen.getByLabelText("Text")).toBeTruthy();
    expect(vi.mocked(api.listMessages).mock.calls.length).toBe(vorher);
  });
});

describe("Einstellungen-Knopf", () => {
  it("Zahnrad mit Label „Einstellungen öffnen“, ruft die Einstellungen auf", async () => {
    const onsettings = vi.fn();
    render(Mailbox, { onsettings });
    const knoepfe = await screen.findAllByRole("button", { name: "Einstellungen öffnen" });
    expect(knoepfe.length).toBeGreaterThan(0);
    for (const k of knoepfe) expect(k.querySelector("svg")).toBeTruthy();
    await fireEvent.click(knoepfe[0]!);
    expect(onsettings).toHaveBeenCalled();
  });
});
