// Regeln: anlegen mit mehreren Bedingungen und Aktionen, anwenden, löschen,
// Reihenfolge, Protokoll.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const gespeichert = {
  id: "r1", name: "Rechnungen", enabled: true, accountId: "a", match: "all" as const,
  conditions: [{ field: "subject" as const, value: "Rechnung" }],
  actions: [{ kind: "move" as const, folderId: 4 }],
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    rulesList: vi.fn(async () => []),
    listAccounts: vi.fn(async () => [{ id: "a", name: "Alice", email: "alice@example.org" }]),
    listFolders: vi.fn(async () => [
      { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
      { id: 4, name: "Rechnungen", displayName: "Rechnungen", delimiter: "/", specialUse: null, selectable: true, total: 0, unread: 0 },
    ]),
    labelsList: vi.fn(async () => [{ name: "Buchhaltung", keyword: "Buchhaltung" }]),
    rulesLog: vi.fn(async () => [{ at: 1_796_464_000, rule: "Rechnungen", accountId: "a", trigger: "new", messages: 2, error: null }]),
    rulesSave: vi.fn(async () => gespeichert),
    rulesDelete: vi.fn(async () => {}),
    rulesReorder: vi.fn(async () => {}),
    rulesRun: vi.fn(async () => ({ rules: 1, messages: 3, errors: 0 })),
  };
});

import * as api from "./api";
import RulesSettings from "./RulesSettings.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Regeln", () => {
  it("neue Regel mit zwei Bedingungen und zwei Aktionen speichern", async () => {
    render(RulesSettings);
    await fireEvent.input(await screen.findByTestId("regel-name"), { target: { value: "Rechnungen" } });
    await fireEvent.change(screen.getByLabelText("Bedingung 1"), { target: { value: "subject" } });
    await fireEvent.input(screen.getByLabelText("Text zu Bedingung 1"), { target: { value: "Rechnung" } });
    await fireEvent.click(screen.getByRole("button", { name: "+ Bedingung" }));
    await fireEvent.change(screen.getByLabelText("Bedingung 2"), { target: { value: "label" } });
    await fireEvent.change(screen.getByLabelText("Aktion 1"), { target: { value: "move" } });
    await fireEvent.change(screen.getByLabelText("Zielordner zu Aktion 1"), { target: { value: "4" } });
    await fireEvent.click(screen.getByRole("button", { name: "+ Aktion" }));
    await fireEvent.change(screen.getByLabelText("Aktion 2"), { target: { value: "markRead" } });
    await fireEvent.change(screen.getByTestId("regel-match"), { target: { value: "any" } });
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    await waitFor(() => expect(api.rulesSave).toHaveBeenCalled());
    const r = vi.mocked(api.rulesSave).mock.calls[0]![0];
    // #143 (Vorgabe Andreas 2026-12-08): Konto ist eine Bedingung; der
    // Zielordner setzt sie auf sein Konto, ein Feld `accountId` gibt es nicht.
    expect(r.accountId).toBeUndefined();
    expect(r).toMatchObject({
      name: "Rechnungen",
      match: "any",
      enabled: true,
      conditions: [
        { field: "account", value: "a" },
        { field: "subject", value: "Rechnung" },
        { field: "label", value: "Buchhaltung" },
      ],
      actions: [{ kind: "move", folderId: 4 }, { kind: "markRead" }],
    });
    expect((await screen.findByRole("status")).textContent).toContain("gespeichert");
  });

  it("bestehende Regel anwenden und erst nach Bestätigung löschen; Protokoll", async () => {
    vi.mocked(api.rulesList).mockResolvedValue([gespeichert, { ...gespeichert, id: "r2", name: "Zweite" }]);
    render(RulesSettings);
    expect(await screen.findByText("2 Nachrichten")).toBeTruthy();
    await fireEvent.click(await screen.findByTestId("regel-anwenden"));
    await waitFor(() => expect(api.rulesRun).toHaveBeenCalledWith("a", 1));
    expect((await screen.findByRole("status")).textContent).toContain("3 Nachrichten");
    await fireEvent.click(screen.getByRole("button", { name: "Zweite früher prüfen" }));
    await waitFor(() => expect(api.rulesReorder).toHaveBeenCalledWith("r2", true));
    await fireEvent.click(screen.getByRole("button", { name: "Löschen …" }));
    expect(api.rulesDelete).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Wirklich löschen" }));
    await waitFor(() => expect(api.rulesDelete).toHaveBeenCalledWith("r1"));
  });

  it("Fehler vom Kern erscheinen", async () => {
    vi.mocked(api.rulesSave).mockRejectedValueOnce("Höchstens eine Verschiebung (Ordner oder Spam) je Regel.");
    render(RulesSettings);
    await fireEvent.input(await screen.findByTestId("regel-name"), { target: { value: "X" } });
    await fireEvent.input(screen.getByLabelText("Text zu Bedingung 1"), { target: { value: "a" } });
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    expect((await screen.findByRole("alert")).textContent).toContain("Höchstens eine Verschiebung");
  });
});
