// mailto-Links: Übernahme nur entsperrt, Schreibfenster vorbelegt (Text vor
// der Signatur), Hinweis auf verworfene Felder, Einstellung je System.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MailtoDraft } from "./api";

let mailtoCb: (() => void) | null = null;
const entwurf: MailtoDraft = {
  to: "bob@example.org",
  cc: "carol@example.org",
  bcc: "",
  subject: "Anfrage",
  body: "Hallo Bob",
  ignored: ["attach"],
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized: true, unlocked: true, autoLockMinutes: 15 })),
    onLocked: vi.fn(async () => () => {}),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    listAccounts: vi.fn(async () => [{ id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" }]),
    listFolders: vi.fn(async () => []),
    listMessages: vi.fn(async () => []),
    mailSyncInfo: vi.fn(async () => []),
    onSync: vi.fn(async () => () => {}),
    uiSelectionGet: vi.fn(async () => null),
    accountSignatureGet: vi.fn(async () => "Alice Beispiel"),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [] })),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    mailtoTake: vi.fn(async () => null),
    onMailto: vi.fn(async (cb: () => void) => {
      mailtoCb = cb;
      return () => {};
    }),
    mailtoStatus: vi.fn(async () => ({ platform: "linux", registered: false, canRegister: true })),
    mailtoRegisterDefault: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import App from "../App.svelte";
import Mailbox from "./Mailbox.svelte";
import DefaultMailSettings from "./DefaultMailSettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  mailtoCb = null;
});
afterEach(cleanup);

describe("mailto-Link öffnen", () => {
  it("Schreibfenster vorbelegt, Text vor der Signatur, nie automatisch gesendet", async () => {
    render(Mailbox, { composeTo: { address: entwurf.to, cc: entwurf.cc, subject: entwurf.subject, body: entwurf.body } });
    const betreff = (await screen.findByTestId("betreff")) as HTMLInputElement;
    expect(betreff.value).toBe("Anfrage");
    await fireEvent.click(screen.getByTestId("nur-text"));
    const text = (await screen.findByTestId("text-eingabe")) as HTMLTextAreaElement;
    expect(text.value.startsWith("Hallo Bob")).toBe(true);
    expect(text.value).toContain("-- \nAlice Beispiel");
    expect(document.body.textContent).toContain("bob@example.org");
    expect(document.body.textContent).toContain("carol@example.org");
  });

  it("entsperrt: Link wird abgeholt, verworfene Felder werden genannt", async () => {
    vi.mocked(api.mailtoTake).mockResolvedValueOnce(entwurf);
    render(App);
    expect((await screen.findByTestId("betreff") as HTMLInputElement).value).toBe("Anfrage");
    expect(api.mailtoTake).toHaveBeenCalled();
    await waitFor(() => expect(screen.getByTestId("toasts").textContent).toContain("nicht übernommen: attach"));
  });

  it("Ereignis während der Arbeit öffnet ein neues Schreibfenster", async () => {
    render(App);
    await waitFor(() => expect(mailtoCb).not.toBeNull());
    await waitFor(() => expect(api.mailtoTake).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId("betreff")).toBeNull();
    vi.mocked(api.mailtoTake).mockResolvedValueOnce({ ...entwurf, ignored: [], subject: "Zweiter Link" });
    mailtoCb!();
    expect((await screen.findByTestId("betreff") as HTMLInputElement).value).toBe("Zweiter Link");
  });

  it("gesperrt: kein Abholen, der Link wartet im Kern", async () => {
    vi.mocked(api.status).mockResolvedValue({ initialized: true, unlocked: false, autoLockMinutes: 15 });
    render(App);
    await screen.findByText(/Secure Mailclient/);
    await waitFor(() => expect(mailtoCb).not.toBeNull());
    mailtoCb!();
    await Promise.resolve();
    expect(api.mailtoTake).not.toHaveBeenCalled();
    vi.mocked(api.status).mockResolvedValue({ initialized: true, unlocked: true, autoLockMinutes: 15 });
  });
});

describe("Einstellungen → Standard-Mailprogramm", () => {
  it("Linux/Windows: Knopf meldet an", async () => {
    render(DefaultMailSettings);
    await fireEvent.click(await screen.findByTestId("standard-festlegen"));
    expect(api.mailtoRegisterDefault).toHaveBeenCalledTimes(1);
    expect((await screen.findByRole("status")).textContent).toContain("öffnet jetzt mailto-Links");
  });

  it("Fehler wird angezeigt", async () => {
    vi.mocked(api.mailtoRegisterDefault).mockRejectedValueOnce("Die App ließ sich nicht als Mailprogramm anmelden.");
    render(DefaultMailSettings);
    await fireEvent.click(await screen.findByTestId("standard-festlegen"));
    expect((await screen.findByRole("alert")).textContent).toContain("nicht als Mailprogramm");
  });

  it("macOS: Anleitung statt Knopf", async () => {
    vi.mocked(api.mailtoStatus).mockResolvedValueOnce({ platform: "macos", registered: null, canRegister: false });
    render(DefaultMailSettings);
    expect((await screen.findByTestId("standard-macos")).textContent).toContain("Standard-E-Mail-Programm");
    expect(screen.queryByTestId("standard-festlegen")).toBeNull();
  });
});
