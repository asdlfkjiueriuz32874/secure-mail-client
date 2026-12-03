// Konten: Bearbeiten verlangt bei neuem Ziel das Passwort; Löschen zeigt den Umfang.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const konto = {
  id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org",
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [konto]),
    updateAccount: vi.fn(async (_id: string, input: { name: string }) => ({ ...konto, ...input })),
    accountDeletionSummary: vi.fn(async () => ({ messages: 12, drafts: 2, outboxUnsent: 1, secretKeys: 1 })),
    deleteAccount: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Accounts from "./Accounts.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Accounts", () => {
  it("Name ändern ohne Passwort", async () => {
    render(Accounts);
    await fireEvent.click(await screen.findByText("Bearbeiten"));
    await fireEvent.input(screen.getByLabelText("Name des Kontos"), { target: { value: "Alice privat" } });
    expect((screen.getByTestId("passwort") as HTMLInputElement).required).toBe(false);
    await fireEvent.click(screen.getByText("Prüfen und speichern"));
    await waitFor(() => expect(api.updateAccount).toHaveBeenCalled());
    const [id, input, pw] = vi.mocked(api.updateAccount).mock.calls[0]!;
    expect(id).toBe("a");
    expect(input.name).toBe("Alice privat");
    expect(pw).toBeNull();
  });

  it("neuer IMAP-Server: Passwort Pflicht und Hinweis auf neu geladene Nachrichten", async () => {
    render(Accounts);
    await fireEvent.click(await screen.findByText("Bearbeiten"));
    const server = screen.getAllByLabelText("Server")[0]!;
    await fireEvent.input(server, { target: { value: "imap.neu.example.org" } });
    expect((screen.getByTestId("passwort") as HTMLInputElement).required).toBe(true);
    expect(screen.getByTestId("neues-postfach")).toBeTruthy();
  });

  it("Löschen zeigt den Umfang inklusive privater Schlüssel und löscht erst nach Bestätigung", async () => {
    render(Accounts);
    await fireEvent.click(await screen.findByText("Löschen …"));
    const umfang = await screen.findByTestId("loesch-umfang");
    expect(umfang.textContent).toContain("12 lokal gespeicherte Nachrichten");
    expect(screen.getByTestId("loesch-schluessel").textContent).toContain("private OpenPGP-Schlüssel");
    expect(api.deleteAccount).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByText("Konto und lokale Daten löschen"));
    await waitFor(() => expect(api.deleteAccount).toHaveBeenCalledWith("a"));
  });
});
