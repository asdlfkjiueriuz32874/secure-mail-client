// Schreibfenster: Fehlt ein Empfängerschlüssel, geht die Nachricht nach
// sichtbarem Hinweis an alle unverschlüsselt (Entscheidung des Inhabers,
// AGENTS.md Abschn. 8). Eine Antwort auf eine verschlüsselte Nachricht
// lässt sich nie unverschlüsselt senden.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { KeyCheck } from "./api";

let antwort: KeyCheck;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async () => antwort),
    sendMessage: vi.fn(async () => 1),
    lookupKeys: vi.fn(async () => [
      {
        fingerprint: "D".repeat(40), userIds: ["Fremd <fremd@example.org>"], emails: ["fremd@example.org"],
        algorithm: "EdDSA", created: 1, expires: null, status: "valid", canEncrypt: true, canSign: true,
        problems: [], sources: ["keyserver"], stored: false,
      },
    ]),
    importFoundKey: vi.fn(async () => ({ needsPassphrase: false, cancelled: false, results: [] })),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    deleteDraft: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import { emptyDraft } from "./format";

const fpr = "0123456789ABCDEF0123456789ABCDEF01234567";

beforeEach(() => {
  vi.mocked(api.sendMessage).mockClear();
  vi.mocked(api.saveDraft).mockClear();
  vi.mocked(api.deleteDraft).mockClear();
});
afterEach(cleanup);

function oeffnen(
  draft = { ...emptyDraft(), to: "bob@example.org, fremd@example.org", subject: "Hallo" },
  onCancel: () => void = () => {},
) {
  return render(Compose, { accountId: "a", initial: draft, onDone: () => {}, onCancel });
}

const senden = () => screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;

describe("Compose", () => {
  it("fehlender Schlüssel: an alle unverschlüsselt, mit Hinweis vor dem Senden", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [
        { email: "bob@example.org", fingerprint: fpr, problem: null },
        { email: "fremd@example.org", fingerprint: null, problem: "missing" },
      ],
    };
    oeffnen();
    const hinweis = await screen.findByTestId("rueckfall");
    expect(hinweis.textContent).toContain("fremd@example.org");
    expect(hinweis.textContent).toContain("alle Empfänger unverschlüsselt");
    expect(screen.getByText("kein Schlüssel")).toBeTruthy();
    expect(screen.queryByTestId("gesperrt")).toBeNull();
    expect(senden().textContent).toContain("Unverschlüsselt senden");
    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    // Eine Nachricht an alle, unverschlüsselt und signiert.
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({
      to: ["bob@example.org", "fremd@example.org"],
      encrypt: false,
      sign: true,
    });
  });

  it("widerrufener Schlüssel wird benannt", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: null, problem: "revoked" }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    await screen.findByText("Schlüssel widerrufen");
    expect(screen.getByTestId("rueckfall")).toBeTruthy();
  });

  it("veralteter Schlüsselstatus: Senden wartet auf die neue Prüfung", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect(senden().textContent).toContain("Verschlüsselt senden");
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [
        { email: "bob@example.org", fingerprint: fpr, problem: null },
        { email: "neu@example.org", fingerprint: null, problem: "missing" },
      ],
    };
    await fireEvent.input(screen.getByLabelText("An"), { target: { value: "bob@example.org, neu@example.org" } });
    expect(senden().disabled).toBe(true);
    await screen.findByTestId("rueckfall");
    await waitFor(() => expect(senden().disabled).toBe(false));
  });

  it("Antwort auf verschlüsselte Nachricht: Verschlüsselung lässt sich nicht abschalten", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "fremd@example.org", fingerprint: null, problem: "missing" }],
    };
    oeffnen({ ...emptyDraft(), to: "fremd@example.org", replyTo: 9, encrypted: true });
    await screen.findByTestId("gesperrt");
    expect(screen.getByTestId("schutzpflicht")).toBeTruthy();
    const box = screen.getByTestId("verschluesseln") as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(true);
    expect(senden().disabled).toBe(true);
    expect(screen.queryByText(/ausdrücklich abschalten/)).toBeNull();
    await fireEvent.submit(senden().closest("form")!);
    expect(api.sendMessage).not.toHaveBeenCalled();
  });

  it("alle Schlüssel gültig: verschlüsselt und signiert, Bezug als lokale Nachricht", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org", replyTo: 9, encrypted: true });
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect(senden().textContent).toContain("Verschlüsselt senden");
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: true, sign: true, replyTo: 9 });
  });

  it("ohne eigenen Schlüssel: unverschlüsselt mit Hinweis", async () => {
    antwort = {
      canEncrypt: false,
      canSign: false,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    await screen.findByText(/kein gültiger eigener Schlüssel/);
    expect((screen.getByTestId("verschluesseln") as HTMLInputElement).disabled).toBe(true);
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect(screen.getByTestId("unverschluesselt")).toBeTruthy();
  });

  it("fehlenden Schlüssel online suchen und übernehmen, danach neu prüfen", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "fremd@example.org", fingerprint: null, problem: "missing" }],
    };
    oeffnen({ ...emptyDraft(), to: "fremd@example.org" });
    const knopf = await screen.findByTestId("online-suchen");
    expect(api.lookupKeys).not.toHaveBeenCalled();
    await fireEvent.click(knopf);
    await waitFor(() => expect(api.lookupKeys).toHaveBeenCalledWith("fremd@example.org"));
    const vorher = vi.mocked(api.checkRecipients).mock.calls.length;
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "fremd@example.org", fingerprint: "D".repeat(40), problem: null }],
    };
    await fireEvent.click(await screen.findByText("Übernehmen"));
    await waitFor(() => expect(api.importFoundKey).toHaveBeenCalledWith("D".repeat(40)));
    await waitFor(() => expect(vi.mocked(api.checkRecipients).mock.calls.length).toBeGreaterThan(vorher));
    await waitFor(() => expect(senden().textContent).toContain("Verschlüsselt senden"));
  });

  it("speichert Entwürfe automatisch im Tresor und übergibt sie beim Senden", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    // HTML ist Standard; dieser Test prüft „Nur Text“ (HTML siehe HtmlEditor.test.ts).
    await fireEvent.click(screen.getByTestId("nur-text"));
    await fireEvent.input(screen.getByLabelText("Text"), { target: { value: "Halbfertiger Text" } });
    await waitFor(() => expect(api.saveDraft).toHaveBeenCalled(), { timeout: 3000 });
    const [konto, id, bezug, inhalt] = vi.mocked(api.saveDraft).mock.calls.at(-1)!;
    expect([konto, id, bezug]).toEqual(["a", null, null]);
    expect(inhalt).toMatchObject({ to: "bob@example.org", body: "Halbfertiger Text", encrypt: true, sign: true, html: null });
    await screen.findByTestId("gespeichert");

    await waitFor(() => expect(senden().disabled).toBe(false));
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ draftId: 77 });
    // Nach dem Senden wird nichts mehr gespeichert (kein neuer Entwurf).
    const n = vi.mocked(api.saveDraft).mock.calls.length;
    await new Promise((r) => setTimeout(r, 1800));
    expect(vi.mocked(api.saveDraft).mock.calls.length).toBe(n);
  }, 8000);

  it("fortgesetzter Entwurf behält die gespeicherte Wahl und wird ungeändert nicht neu gespeichert", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org", body: "x", draftId: 5, encrypt: false, sign: true });
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect((screen.getByTestId("verschluesseln") as HTMLInputElement).checked).toBe(false);
    await new Promise((r) => setTimeout(r, 1800));
    expect(api.saveDraft).not.toHaveBeenCalled();
  }, 6000);

  it("Verwerfen löscht den Entwurf erst nach Bestätigung", async () => {
    antwort = { canEncrypt: false, canSign: false, recipients: [] };
    const zu = vi.fn();
    oeffnen({ ...emptyDraft(), to: "bob@example.org", body: "x", draftId: 5, encrypt: false, sign: false }, zu);
    await fireEvent.click(screen.getByTestId("verwerfen"));
    expect(api.deleteDraft).not.toHaveBeenCalled();
    expect(zu).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByTestId("verwerfen"));
    await waitFor(() => expect(api.deleteDraft).toHaveBeenCalledWith("a", 5));
    expect(zu).toHaveBeenCalled();
  });
});
