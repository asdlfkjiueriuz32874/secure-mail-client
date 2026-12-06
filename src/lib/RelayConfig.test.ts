// Konfiguration vom Relay: Laden nur mit Token, Vorschau ohne Passwörter,
// Anwenden → Neustart, Fehler je Eintrag; vom Relay eingerichtete Konten
// sind schreibgeschützt.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const vorschau = {
  accounts: [{ id: "alice-mail", name: "Alice", email: "alice@example.org", imap: "imap.example.org:993", smtp: "smtp.example.org:465", exists: false }],
  dav: [{ id: "alice-dav", name: "Kalender", url: "https://dav.example.org/", exists: true }],
  released: 1,
};
const konto = {
  id: "acc-1", name: "Alice", email: "alice@example.org", username: "alice",
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    relayGet: vi.fn(async () => ({ enabled: true, url: "wss://relay.example.org/v1/tunnel", pin: null, hasToken: true, tokenStored: true })),
    relayStatus: vi.fn(async () => ({ state: "connected", error: null })),
    relayConfigFetch: vi.fn(async () => vorschau),
    relayConfigApply: vi.fn(async () => ({ entries: [{ kind: "account", id: "alice-mail", name: "Alice", ok: true, error: null }], released: 1 })),
    appRestart: vi.fn(async () => {}),
    relayManaged: vi.fn(async () => ({ accounts: ["acc-1"], dav: [] })),
    listAccounts: vi.fn(async () => [konto]),
    mailSyncInfo: vi.fn(async () => []),
    accountSignatureGet: vi.fn(async () => ""),
  };
});

import * as api from "./api";
import Accounts from "./Accounts.svelte";
import RelaySettings from "./RelaySettings.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Konfiguration vom Relay", () => {
  it("laden, Vorschau ohne Passwörter, anwenden und neu starten", async () => {
    render(RelaySettings);
    await fireEvent.click(await screen.findByTestId("relay-config-laden"));
    const v = await screen.findByTestId("relay-config-vorschau");
    expect(v.textContent).toContain("alice@example.org");
    expect(v.textContent).toContain("IMAP imap.example.org:993");
    expect(v.textContent).toContain("wird aktualisiert");
    expect(v.textContent).toContain("1 bisher vom Relay eingerichtete");
    expect(v.textContent).not.toMatch(/passwor[dt]:/i);
    expect(api.appRestart).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByTestId("relay-config-anwenden"));
    await waitFor(() => expect(api.relayConfigApply).toHaveBeenCalled());
    await waitFor(() => expect(api.appRestart).toHaveBeenCalled());
  });

  it("Fehler einzelner Einträge: kein automatischer Neustart", async () => {
    vi.mocked(api.relayConfigApply).mockResolvedValueOnce({
      entries: [
        { kind: "account", id: "alice-mail", name: "Alice", ok: true, error: null },
        { kind: "dav", id: "alice-dav", name: "Kalender", ok: false, error: "Anmeldung abgelehnt" },
      ],
      released: 0,
    });
    render(RelaySettings);
    await fireEvent.click(await screen.findByTestId("relay-config-laden"));
    await fireEvent.click(await screen.findByTestId("relay-config-anwenden"));
    const f = await screen.findByTestId("relay-config-fehler");
    expect(f.textContent).toContain("Kalender: Anmeldung abgelehnt");
    expect(api.appRestart).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByTestId("relay-config-neustart"));
    expect(api.appRestart).toHaveBeenCalled();
  });

  it("ohne Token kein Abruf", async () => {
    vi.mocked(api.relayGet).mockResolvedValueOnce({ enabled: false, url: "", pin: null, hasToken: false, tokenStored: false });
    render(RelaySettings);
    const knopf = (await screen.findByTestId("relay-config-laden")) as HTMLButtonElement;
    expect(knopf.disabled).toBe(true);
    expect(screen.getByTestId("relay-config-token")).toBeTruthy();
  });

  it("Abruffehler wird angezeigt", async () => {
    vi.mocked(api.relayConfigFetch).mockRejectedValueOnce("Für dieses Token liegt am Relay keine Konfiguration vor.");
    render(RelaySettings);
    await fireEvent.click(await screen.findByTestId("relay-config-laden"));
    expect((await screen.findByRole("alert")).textContent).toContain("keine Konfiguration");
    expect(screen.queryByTestId("relay-config-vorschau")).toBeNull();
  });

  it("vom Relay eingerichtetes Konto: gekennzeichnet, ohne Bearbeiten und Löschen", async () => {
    render(Accounts);
    expect(await screen.findByTestId("vom-relay")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Bearbeiten" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Löschen …" })).toBeNull();
    expect(screen.queryByTestId("passwort-entfernen")).toBeNull();
    // Testen bleibt möglich.
    expect(screen.getByRole("button", { name: "Testen" })).toBeTruthy();
  });

  it("manuelles Konto bleibt bearbeitbar", async () => {
    vi.mocked(api.relayManaged).mockResolvedValueOnce({ accounts: [], dav: [] });
    render(Accounts);
    expect(await screen.findByRole("button", { name: "Bearbeiten" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Löschen …" })).toBeTruthy();
    expect(screen.queryByTestId("vom-relay")).toBeNull();
  });
});
