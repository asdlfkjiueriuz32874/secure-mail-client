// Etappe 19: Schlüssel erzeugen und exportieren, Autocrypt-Angebot,
// Inline-PGP-Hinweis.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const basis = {
  algorithm: "EdDSA Ed25519",
  created: 1_796_000_000,
  expires: null,
  status: "valid",
  canEncrypt: true,
  canSign: true,
  problems: [],
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listKeys: vi.fn(async () => [
      { ...basis, fingerprint: "a".repeat(40), userIds: ["Alice <alice@example.org>"], emails: ["alice@example.org"], secret: true, accountId: "acc" },
      { ...basis, fingerprint: "b".repeat(40), userIds: ["Bob <bob@example.org>"], emails: ["bob@example.org"], secret: false, accountId: null },
    ]),
    listAccounts: vi.fn(async () => [{ id: "acc", name: "Alice", email: "alice@example.org" }]),
    lookupKeys: vi.fn(async () => [
      { ...basis, fingerprint: "c".repeat(40), userIds: ["Gerd <gerd@example.org>"], emails: ["gerd@example.org"], sources: ["wkd"], stored: false },
    ]),
    importFoundKey: vi.fn(async () => ({ needsPassphrase: false, cancelled: false, results: [] })),
    publishKey: vi.fn(async () => ({ fingerprint: "a".repeat(40), addresses: { "alice@example.org": "pending" } })),
    setKeyDrop: vi.fn(async () => {}),
    onKeysDropped: vi.fn(async () => () => {}),
    generateKey: vi.fn(async () => ({ ...basis, fingerprint: "d".repeat(40), userIds: ["Alice <alice@example.org>"], emails: ["alice@example.org"] })),
    exportKey: vi.fn(async () => true),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    autocryptGet: vi.fn(async () => true),
    autocryptSet: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Keys from "./Keys.svelte";
import MessageView from "./MessageView.svelte";
import CryptoSettings from "./CryptoSettings.svelte";
import type { ReadResult } from "./api";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

const pw = () => Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, "0")).join("");

describe("Schlüssel erzeugen und exportieren", () => {
  it("Erzeugen nur nach Kontowahl und Bestätigung", async () => {
    render(Keys);
    await screen.findByTestId("eigener-schluessel");
    const start = screen.getByTestId("erzeugen-start") as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    await fireEvent.change(screen.getByTestId("erzeugen-konto"), { target: { value: "acc" } });
    expect(start.disabled).toBe(false);
    await fireEvent.click(start);
    expect(api.generateKey).not.toHaveBeenCalled();
    expect(screen.getByTestId("erzeugen").textContent).toContain("gültig 3 Jahre");
    await fireEvent.click(screen.getByTestId("erzeugen-ja"));
    await waitFor(() => expect(api.generateKey).toHaveBeenCalledWith("acc"));
    expect((await screen.findByRole("status")).textContent).toContain("Neuer Schlüssel erzeugt");
  });

  it("Öffentlich exportieren ohne Passphrase", async () => {
    render(Keys);
    await fireEvent.click(await screen.findByTestId("export-oeffentlich"));
    await waitFor(() => expect(api.exportKey).toHaveBeenCalledWith("a".repeat(40), false));
  });

  it("Privat exportieren nur mit gleicher Passphrase ab 12 Zeichen", async () => {
    render(Keys);
    await fireEvent.click(await screen.findByTestId("export-privat"));
    const ja = screen.getByTestId("export-privat-ja") as HTMLButtonElement;
    expect(ja.disabled).toBe(true);
    const kurz = pw().slice(0, 8);
    await fireEvent.input(screen.getByTestId("export-pw"), { target: { value: kurz } });
    await fireEvent.input(screen.getByTestId("export-pw2"), { target: { value: kurz } });
    expect(ja.disabled).toBe(true);
    const p = pw();
    await fireEvent.input(screen.getByTestId("export-pw"), { target: { value: p } });
    await fireEvent.input(screen.getByTestId("export-pw2"), { target: { value: p + "x" } });
    expect(ja.disabled).toBe(true);
    expect(screen.getByText("Die Passphrasen stimmen nicht überein.")).toBeTruthy();
    await fireEvent.input(screen.getByTestId("export-pw2"), { target: { value: p } });
    expect(ja.disabled).toBe(false);
    await fireEvent.click(ja);
    await waitFor(() => expect(api.exportKey).toHaveBeenCalledWith("a".repeat(40), true, p));
    await waitFor(() => expect(screen.queryByTestId("export-form")).toBeNull());
  });
});

function lesen(extra: Partial<ReadResult> = {}, crypto: Partial<NonNullable<ReadResult["crypto"]>> = {}): ReadResult {
  return {
    state: "ok",
    view: { subject: "Hallo", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: false, hasHtml: false, attachments: [] },
    crypto: { encrypted: false, decryptError: null, signatures: [], protectedSubject: false, inlinePgp: false, ...crypto },
    ...extra,
  };
}

describe("Autocrypt und Inline-PGP in der Nachricht", () => {
  const angebot = { email: "bob@example.org", fingerprint: "e".repeat(40), known: false, otherKey: false };

  it("Angebot erst nach Prüfen und Übernehmen", async () => {
    const onAutocryptImport = vi.fn(async () => {});
    render(MessageView, { result: lesen({ autocrypt: angebot }), onAutocryptImport });
    expect(screen.getByTestId("autocrypt-angebot").textContent).toContain("bob@example.org bietet einen Schlüssel an");
    await fireEvent.click(screen.getByTestId("autocrypt-pruefen"));
    expect(onAutocryptImport).not.toHaveBeenCalled();
    expect(screen.getByTestId("autocrypt-angebot").textContent).toContain("EEEE");
    await fireEvent.click(screen.getByTestId("autocrypt-ja"));
    await waitFor(() => expect(onAutocryptImport).toHaveBeenCalledTimes(1));
    expect(await screen.findByTestId("autocrypt-fertig")).toBeTruthy();
  });

  it("Anderer vorhandener Schlüssel: nur Hinweis, kein Übernehmen", () => {
    render(MessageView, { result: lesen({ autocrypt: { ...angebot, otherKey: true } }), onAutocryptImport: vi.fn() });
    expect(screen.getByTestId("autocrypt-anderer").textContent).toContain("Der vorhandene bleibt");
    expect(screen.queryByTestId("autocrypt-pruefen")).toBeNull();
  });

  it("Bekannter Schlüssel: kein Hinweis", () => {
    render(MessageView, { result: lesen({ autocrypt: { ...angebot, known: true } }), onAutocryptImport: vi.fn() });
    expect(screen.queryByTestId("autocrypt-angebot")).toBeNull();
    expect(screen.queryByTestId("autocrypt-anderer")).toBeNull();
  });

  it("Inline-PGP: ausgeblendeter Text wird gemeldet", () => {
    render(MessageView, { result: lesen({}, { encrypted: true, inlinePgp: true, inlineOutside: true }) });
    expect(screen.getByTestId("inline-pgp")).toBeTruthy();
    expect(screen.getByTestId("inline-aussen").textContent).toContain("ausgeblendet");
  });
});

describe("Autocrypt-Einstellung", () => {
  it("abschaltbar", async () => {
    render(CryptoSettings);
    const box = (await screen.findByTestId("autocrypt-senden")) as HTMLInputElement;
    expect(box.checked).toBe(true);
    await fireEvent.click(box);
    await waitFor(() => expect(api.autocryptSet).toHaveBeenCalledWith(false));
  });
});
