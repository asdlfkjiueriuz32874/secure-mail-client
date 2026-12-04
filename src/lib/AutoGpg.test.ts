// Etappe 12: automatische Verschlüsselung (Einstellung, Status im
// Schreibfenster), Weiterleiten (auch verschlüsselter Nachrichten) und
// „Verschlüsselte Nachrichten durchsuchbar machen“ mit Bestätigung beim
// Abschalten. Die Schlüssellogik selbst prüft der Kern (pgp_senden.rs).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { KeyCheck } from "./api";

let antwort: KeyCheck;
let krypto = { autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 };
const fpr = "A".repeat(40);

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async () => antwort),
    sendMessage: vi.fn(async () => 1),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    deleteDraft: vi.fn(async () => {}),
    cryptoPreferencesGet: vi.fn(async () => krypto),
    cryptoPreferencesSet: vi.fn(async (autoEncrypt: boolean, searchEncrypted: boolean) => {
      krypto = { autoEncrypt, searchEncrypted, pendingCopies: 0 };
      return krypto;
    }),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import CryptoSettings from "./CryptoSettings.svelte";
import { emptyDraft, forwardDraft } from "./format";

const alleMitSchluessel = (): KeyCheck => ({
  canEncrypt: true,
  canSign: true,
  recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
});

beforeEach(() => {
  vi.clearAllMocks();
  krypto = { autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 };
  antwort = alleMitSchluessel();
});
afterEach(cleanup);

function oeffnen(draft = { ...emptyDraft(), to: "bob@example.org", subject: "Hallo" }) {
  return render(Compose, { accountId: "a", initial: draft, onDone: () => {}, onCancel: () => {} });
}
const status = () => screen.getByTestId("schloss-status");
const senden = () => screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;

describe("Automatisch verschlüsseln", () => {
  it("alle Empfänger mit Schlüssel: verschlüsselt, sichtbar und mit ARIA-Label", async () => {
    oeffnen();
    await waitFor(() => expect(status().textContent).toContain("Verschlüsselt"));
    expect(status().getAttribute("aria-label")).toBe("Nachricht wird verschlüsselt gesendet");
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: true });
  });

  it("ein Empfänger ohne Schlüssel: Hinweis mit Adresse, nichts still unverschlüsselt", async () => {
    antwort = {
      ...alleMitSchluessel(),
      recipients: [
        { email: "bob@example.org", fingerprint: fpr, problem: null },
        { email: "neu@example.org", fingerprint: null, problem: "missing" },
      ],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org, neu@example.org" });
    expect((await screen.findByTestId("rueckfall")).textContent).toContain("neu@example.org");
    await waitFor(() => expect(status().textContent).toContain("Unverschlüsselt"));
    expect(status().getAttribute("aria-label")).toBe("Nachricht wird unverschlüsselt gesendet");
    expect(senden().textContent).toContain("Unverschlüsselt senden");
  });

  it("Einstellung aus: nicht vorgewählt, manuell einschaltbar (Override je Nachricht)", async () => {
    krypto = { autoEncrypt: false, searchEncrypted: false, pendingCopies: 0 };
    oeffnen();
    await waitFor(() => expect(api.checkRecipients).toHaveBeenCalled());
    const box = (await screen.findByTestId("verschluesseln")) as HTMLInputElement;
    await waitFor(() => expect(box.checked).toBe(false));
    expect(status().textContent).toContain("Unverschlüsselt");
    await fireEvent.click(box);
    await waitFor(() => expect(status().textContent).toContain("Verschlüsselt"));
  });

  it("Override aus bei vorhandenen Schlüsseln", async () => {
    oeffnen();
    const box = (await screen.findByTestId("verschluesseln")) as HTMLInputElement;
    await waitFor(() => expect(box.checked).toBe(true));
    await fireEvent.click(box);
    await waitFor(() => expect(status().textContent).toContain("Unverschlüsselt"));
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: false });
  });

  it("Antwort auf verschlüsselte Nachricht: automatisch verschlüsselt, auch wenn die Einstellung aus ist", async () => {
    krypto = { autoEncrypt: false, searchEncrypted: false, pendingCopies: 0 };
    oeffnen({ ...emptyDraft(), to: "bob@example.org", replyTo: 4, encrypted: true });
    await waitFor(() => expect(status().textContent).toContain("Verschlüsselt"));
    expect((screen.getByTestId("verschluesseln") as HTMLInputElement).disabled).toBe(true);
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: true, replyTo: 4 });
  });

  it("Antwort ohne Schlüssel des Empfängers: gesperrt statt unverschlüsselt", async () => {
    antwort = { ...alleMitSchluessel(), recipients: [{ email: "bob@example.org", fingerprint: null, problem: "expired" }] };
    oeffnen({ ...emptyDraft(), to: "bob@example.org", replyTo: 4, encrypted: true });
    await screen.findByTestId("gesperrt");
    expect(status().textContent).toContain("Gesperrt");
    expect(senden().disabled).toBe(true);
  });
});

describe("Weiterleiten", () => {
  const info = {
    subject: "WG: Angebot",
    quote: "> Von: Bob <bob@example.org>\n> Betreff: Angebot\n>\n> Text",
    from: "Bob <bob@example.org>",
    encrypted: true,
    attachments: [{ index: 0, name: "plan.pdf", mime: "application/pdf", size: 1200 }],
  };

  it("verschlüsselte Nachricht: nur verschlüsselt, Zitat als Blockzitat, Anhänge mitsenden", async () => {
    antwort = { ...alleMitSchluessel(), recipients: [{ email: "carol@example.org", fingerprint: fpr, problem: null }] };
    oeffnen({ ...forwardDraft(info, 12), to: "carol@example.org" });
    expect(screen.getByRole("heading", { name: "Weiterleiten" })).toBeTruthy();
    expect(screen.getByTestId("schutzpflicht").textContent).toContain("Weiterleitung");
    const box = screen.getByTestId("anhaenge-mitsenden") as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(screen.getByTestId("weiterleitung-anhaenge").textContent).toContain("plan.pdf");
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    const d = vi.mocked(api.sendMessage).mock.calls[0]![1];
    expect(d).toMatchObject({ encrypt: true, forwardOf: 12, forwardAttachments: true, replyTo: null });
    expect(d.html).toContain("<blockquote>");
    expect(d.html).toContain("Von: Bob &lt;bob@example.org&gt;");
  });

  it("Anhänge abwählbar; Entwurf merkt sich die Weiterleitung", async () => {
    antwort = { ...alleMitSchluessel(), recipients: [{ email: "carol@example.org", fingerprint: fpr, problem: null }] };
    oeffnen({ ...forwardDraft({ ...info, encrypted: false }, 12), to: "carol@example.org" });
    await fireEvent.click(screen.getByTestId("anhaenge-mitsenden"));
    await waitFor(() => expect(api.saveDraft).toHaveBeenCalled(), { timeout: 3000 });
    expect(vi.mocked(api.saveDraft).mock.calls.at(-1)![4]).toBe(12);
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ forwardAttachments: false });
  });
});

describe("Einstellungen Verschlüsselung", () => {
  it("Schalter speichern; Abschalten der Suche erst nach Bestätigung", async () => {
    krypto = { autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 };
    render(CryptoSettings);
    const auto = (await screen.findByTestId("auto-verschluesseln")) as HTMLInputElement;
    expect(auto.checked).toBe(true);
    await fireEvent.click(auto);
    await waitFor(() => expect(api.cryptoPreferencesSet).toHaveBeenLastCalledWith(false, false));

    const suche = screen.getByTestId("suche-verschluesselt") as HTMLInputElement;
    expect(suche.checked).toBe(false);
    await fireEvent.click(suche);
    await waitFor(() => expect(api.cryptoPreferencesSet).toHaveBeenLastCalledWith(false, true));
    await waitFor(() => expect((screen.getByTestId("suche-verschluesselt") as HTMLInputElement).checked).toBe(true));

    // Abschalten: zuerst Rückfrage, nichts gespeichert.
    const n = vi.mocked(api.cryptoPreferencesSet).mock.calls.length;
    await fireEvent.click(screen.getByTestId("suche-verschluesselt"));
    expect(await screen.findByTestId("suche-aus-bestaetigen")).toBeTruthy();
    expect(vi.mocked(api.cryptoPreferencesSet).mock.calls.length).toBe(n);
    await fireEvent.click(screen.getByRole("button", { name: "Abschalten und löschen" }));
    await waitFor(() => expect(api.cryptoPreferencesSet).toHaveBeenLastCalledWith(false, false));
  });
});
