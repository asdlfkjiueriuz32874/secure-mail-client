// Schlüsselverwaltung: getrennte Ansicht, Online-Suche nur auf Knopfdruck,
// Übernahme und Veröffentlichen nur nach Bestätigung, Ablegen nur solange offen.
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
  };
});

import * as api from "./api";
import Keys from "./Keys.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Keys", () => {
  it("trennt eigene Schlüssel und Kontakte, Filter wirkt", async () => {
    render(Keys);
    expect((await screen.findByTestId("eigener-schluessel")).textContent).toContain("Alice");
    expect(screen.getByTestId("kontakt-schluessel").textContent).toContain("Bob");
    await fireEvent.input(screen.getByPlaceholderText(/Name, Adresse/), { target: { value: "bob" } });
    expect(screen.queryByTestId("eigener-schluessel")).toBeNull();
    expect(screen.getByTestId("kontakt-schluessel")).toBeTruthy();
  });

  it("sucht nur auf Knopfdruck und übernimmt erst nach Klick", async () => {
    render(Keys);
    await screen.findByTestId("kontakt-schluessel");
    // Design: Online-Suche als eigene Ansicht im Umschalter.
    await fireEvent.click(screen.getByRole("radio", { name: "Online suchen" }));
    expect(api.lookupKeys).not.toHaveBeenCalled();
    await fireEvent.input(screen.getByLabelText("E-Mail-Adresse"), { target: { value: "gerd@example.org" } });
    await fireEvent.click(screen.getByText("Suchen"));
    const treffer = await screen.findByTestId("gefunden");
    expect(api.lookupKeys).toHaveBeenCalledWith("gerd@example.org");
    expect(treffer.textContent).toContain("Web Key Directory");
    expect(api.importFoundKey).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByText("Übernehmen"));
    await waitFor(() => expect(api.importFoundKey).toHaveBeenCalledWith("c".repeat(40)));
    await screen.findByText("Bereits übernommen.");
  });

  it("veröffentlicht erst nach Bestätigung", async () => {
    render(Keys);
    await screen.findByTestId("eigener-schluessel");
    await fireEvent.click(screen.getByText("Veröffentlichen …"));
    expect(api.publishKey).not.toHaveBeenCalled();
    expect(screen.getByTestId("veroeffentlichen-hinweis").textContent).toContain("keys.openpgp.org");
    await fireEvent.click(screen.getByText("Jetzt veröffentlichen"));
    await waitFor(() => expect(api.publishKey).toHaveBeenCalledWith("acc"));
    await screen.findByText(/Bestätigungsmail verschickt/);
  });

  it("Ablegen nur, solange die Ansicht offen ist", async () => {
    const r = render(Keys);
    await waitFor(() => expect(api.setKeyDrop).toHaveBeenCalledWith(true));
    r.unmount();
    expect(api.setKeyDrop).toHaveBeenLastCalledWith(false);
  });
});
