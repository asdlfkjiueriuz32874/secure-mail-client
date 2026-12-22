// #193: Lokale Entwürfe bleiben zum Bearbeiten offen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

let syncCb: ((e: { accountId: string; state: string; message: string | null }) => void) | null = null;
const konto = (id: string, name: string) => ({
  id, name, email: `${name}@example.org`, username: `${name}@example.org`,
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
});
const gespeichert = {
  id: 3, to: "bob@example.org", cc: "", bcc: "", subject: "Angebot 193", body: "Entwurfstext",
  encrypt: false, sign: false, replyTo: null, protected: false, updated: 1_796_300_000,
  html: null, forwardOf: null, attachments: [],
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [konto("a", "alice"), konto("b", "berta")]),
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 0, unread: 0, drafts: 0 },
    ]),
    listMessages: vi.fn(async () => []),
    listDrafts: vi.fn(async () => [{ id: 3, to: "bob@example.org", subject: "Angebot 193", protected: false, updated: 1_796_300_000 }]),
    openDraft: vi.fn(async () => gespeichert),
    saveDraft: vi.fn(async () => 3),
    onSync: vi.fn(async (cb: typeof syncCb) => {
      syncCb = cb;
      return () => {};
    }),
    listUnifiedInbox: vi.fn(async () => []),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => null),
    uiSelectionSet: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Mailbox from "./Mailbox.svelte";
import { prefs } from "./prefs.svelte";

afterEach(cleanup);

describe("lokale Entwürfe", () => {
  it("bleibt nach einem Abgleich offen, auch wenn man aus „Alle Posteingänge“ kommt", async () => {
    prefs.readerCollapsed = false;
    render(Mailbox);
    await fireEvent.click(await screen.findByText("Alle Posteingänge"));
    await new Promise((r) => setTimeout(r, 200));
    await fireEvent.click(screen.getAllByText("Entwürfe (lokal)")[0]!);
    await fireEvent.click(await screen.findByText("Angebot 193"));
    await waitFor(() => expect((screen.getByLabelText("Betreff") as HTMLInputElement).value).toBe("Angebot 193"));
    syncCb!({ accountId: "a", state: "done", message: null });
    await new Promise((r) => setTimeout(r, 50));
    expect((screen.getByLabelText("Betreff") as HTMLInputElement).value).toBe("Angebot 193");
    expect(screen.getByText("Angebot 193")).toBeTruthy();
  });

  it("Doppelklick lädt den offenen Entwurf nicht neu (Eingaben bleiben)", async () => {
    prefs.readerCollapsed = false;
    render(Mailbox);
    await screen.findByText("Alle Posteingänge");
    await new Promise((r) => setTimeout(r, 200));
    await fireEvent.click(screen.getAllByText("Entwürfe (lokal)")[0]!);
    const eintrag = await screen.findByText("Angebot 193");
    await fireEvent.click(eintrag);
    const betreff = (await screen.findByLabelText("Betreff")) as HTMLInputElement;
    await fireEvent.input(betreff, { target: { value: "Geändert" } });
    await fireEvent.dblClick(screen.getByText("Angebot 193"));
    await fireEvent.click(screen.getByText("Angebot 193"));
    await new Promise((r) => setTimeout(r, 50));
    expect((screen.getByLabelText("Betreff") as HTMLInputElement).value).toBe("Geändert");
  });

  it("Eingaben bleiben stehen und werden unter derselben Nummer gespeichert", async () => {
    prefs.readerCollapsed = false;
    render(Mailbox);
    await screen.findByText("Alle Posteingänge");
    await new Promise((r) => setTimeout(r, 200));
    await fireEvent.click(screen.getAllByText("Entwürfe (lokal)")[0]!);
    await fireEvent.click(await screen.findByText("Angebot 193"));
    const betreff = (await screen.findByLabelText("Betreff")) as HTMLInputElement;
    await fireEvent.input(betreff, { target: { value: "Neu gefasst" } });
    expect(betreff.value).toBe("Neu gefasst");
    await waitFor(() => expect(api.saveDraft).toHaveBeenCalled(), { timeout: 3000 });
    const [konto, id, , daten] = vi.mocked(api.saveDraft).mock.calls[0]!;
    expect([konto, id, daten.subject]).toEqual(["a", 3, "Neu gefasst"]);
  });
});
