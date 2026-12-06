// OpenPGP-Schlüssel in Kontakten (vCard KEY): Anzeige mit Abgleich gegen den
// Schlüsselbund, Übernahme, Bearbeiten (behalten, entfernen, hinzufügen).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const FP_BOB = "A1B2C3D4E5F60718293A4B5C6D7E8F9012345678";
const FP_ALT = "FFFF0000FFFF0000FFFF0000FFFF0000FFFF0000";
const FP_RING = "1234567890ABCDEF1234567890ABCDEF12345678";

const ansicht = (keys: unknown[]) => ({
  kind: "contact", id: 5, collectionId: 2, mine: null,
  server: {
    fullName: "Bob Beispiel", given: "Bob", family: "Beispiel", org: "", note: "",
    emails: [{ kind: "work", value: "bob@example.org" }], phones: [], keys,
  },
});
const schluessel = (index: number, fingerprint: string | null, extra: object = {}) => ({
  index, openpgp: true, fingerprint, userIds: ["Bob Beispiel <bob@example.org>"], emails: ["bob@example.org"], uri: null, secret: false, ...extra,
});
const bund = (fingerprint: string, email: string) => ({
  fingerprint, userIds: [`X <${email}>`], emails: [email], algorithm: "Ed25519", created: 0, expires: null,
  status: "valid", canEncrypt: true, canSign: true, problems: [], secret: false, accountId: null,
});

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davItem: vi.fn(),
    listKeys: vi.fn(async () => []),
    davContactKeyImport: vi.fn(async () => ({ needsPassphrase: false, cancelled: false, results: [{ fingerprint: FP_BOB, action: "new", secret: false, info: null, message: null }] })),
    davSaveContact: vi.fn(async () => ({ id: 5, outcome: "sent" })),
  };
});

import * as api from "./api";
import ContactPanel from "./ContactPanel.svelte";

const props = () => ({ itemId: 5, creating: false, books: [], oncompose: () => {}, onchanged: () => {}, oncancel: () => {} });

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Kontakt-Schlüssel", () => {
  it("zeigt Abgleich: fehlt, abweichend, vorhanden, Verweis, privat", async () => {
    vi.mocked(api.davItem).mockResolvedValue(
      ansicht([
        schluessel(0, FP_BOB),
        schluessel(1, null, { uri: "https://example.org/bob.asc" }),
        schluessel(2, FP_RING),
        schluessel(3, FP_ALT, { secret: true }),
      ]) as never,
    );
    vi.mocked(api.listKeys).mockResolvedValue([bund(FP_RING, "carol@example.org")] as never);
    render(ContactPanel, props());
    const liste = await screen.findByTestId("kontakt-schluessel");
    await waitFor(() => expect(liste.textContent).toContain("Im Schlüsselbund."));
    expect(liste.textContent).toContain("Nicht im Schlüsselbund.");
    expect(liste.textContent).toContain("Verweis: https://example.org/bob.asc");
    expect(liste.textContent).toContain("Wird nicht automatisch abgerufen.");
    expect(liste.textContent).toContain("privaten Schlüssel");
    // Nur der fehlende Schlüssel lässt sich übernehmen.
    const knoepfe = screen.getAllByTestId("schluessel-uebernehmen");
    expect(knoepfe).toHaveLength(1);
    await fireEvent.click(knoepfe[0]!);
    await waitFor(() => expect(api.davContactKeyImport).toHaveBeenCalledWith(5, 0));
  });

  it("meldet einen abweichenden Schlüssel im Schlüsselbund", async () => {
    vi.mocked(api.davItem).mockResolvedValue(ansicht([schluessel(0, FP_BOB)]) as never);
    vi.mocked(api.listKeys).mockResolvedValue([bund(FP_RING, "bob@example.org")] as never);
    render(ContactPanel, props());
    const liste = await screen.findByTestId("kontakt-schluessel");
    await waitFor(() => expect(liste.textContent).toContain("Abweichend"));
  });

  it("ohne Änderung an den Schlüsseln: keys = null", async () => {
    vi.mocked(api.davItem).mockResolvedValue(ansicht([schluessel(0, FP_BOB)]) as never);
    render(ContactPanel, props());
    await fireEvent.click(await screen.findByTestId("kontakt-bearbeiten"));
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.davSaveContact).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveContact).mock.calls[0]![2].keys).toBeNull();
  });

  it("entfernen und aus dem Schlüsselbund hinzufügen", async () => {
    vi.mocked(api.davItem).mockResolvedValue(ansicht([schluessel(0, FP_BOB), schluessel(1, FP_ALT)]) as never);
    vi.mocked(api.listKeys).mockResolvedValue([bund(FP_RING, "bob@example.org")] as never);
    render(ContactPanel, props());
    await fireEvent.click(await screen.findByTestId("kontakt-bearbeiten"));
    const feld = screen.getByTestId("kontakt-schluessel-bearbeiten");
    const entfernen = Array.from(feld.querySelectorAll("button")).filter((b) => b.getAttribute("aria-label")?.startsWith("Schlüssel "));
    await fireEvent.click(entfernen[0]!);
    const wahl = (await screen.findByLabelText("Schlüssel aus dem Schlüsselbund hinzufügen")) as HTMLSelectElement;
    expect(wahl.textContent).toContain("(passt zur Adresse)");
    await fireEvent.change(wahl, { target: { value: FP_RING } });
    await fireEvent.click(screen.getByRole("button", { name: "Hinzufügen" }));
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.davSaveContact).toHaveBeenCalled());
    expect(vi.mocked(api.davSaveContact).mock.calls[0]![2].keys).toEqual([{ keep: 1 }, { fingerprint: FP_RING }]);
  });
});
