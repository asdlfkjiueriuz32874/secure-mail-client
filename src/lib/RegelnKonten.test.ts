// #143: Konto als Bedingung. Ohne Konto-Bedingung gilt eine Regel für alle
// Konten; Verschieben setzt das Konto des Zielordners; „Jetzt anwenden“
// läuft über die Posteingänge aller betroffenen Konten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Rule } from "./api";

const ordner: Record<string, unknown[]> = {
  a: [
    { id: 1, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
    { id: 4, name: "Rechnungen", displayName: "Rechnungen", delimiter: "/", specialUse: null, selectable: true, total: 0, unread: 0 },
  ],
  b: [
    { id: 11, name: "INBOX", displayName: "INBOX", delimiter: "/", specialUse: "inbox", selectable: true, total: 1, unread: 0 },
    { id: 14, name: "Archiv", displayName: "Archiv", delimiter: "/", specialUse: null, selectable: true, total: 0, unread: 0 },
  ],
};
let regeln: Rule[] = [];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    rulesList: vi.fn(async () => regeln),
    listAccounts: vi.fn(async () => [
      { id: "a", name: "Alice", email: "alice@example.org" },
      { id: "b", name: "Bob", email: "bob@example.org" },
    ]),
    listFolders: vi.fn(async (acc: string) => ordner[acc] ?? []),
    labelsList: vi.fn(async () => []),
    rulesLog: vi.fn(async () => []),
    rulesSave: vi.fn(async (r: Rule) => ({ ...r, id: "neu" })),
    rulesRun: vi.fn(async () => ({ rules: 1, messages: 2, errors: 0 })),
  };
});

import * as api from "./api";
import RulesSettings from "./RulesSettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  regeln = [];
});
afterEach(cleanup);

const gesendet = () => vi.mocked(api.rulesSave).mock.calls[0]![0];

describe("Regeln mit Konto als Bedingung (#143)", () => {
  it("neue Regel ohne Konto-Bedingung gilt für alle Konten", async () => {
    render(RulesSettings);
    expect((await screen.findByTestId("regel-konten")).textContent).toContain("Alle Konten");
    expect(screen.queryByRole("combobox", { name: "Konto" })).toBeNull();
    await fireEvent.input(screen.getByTestId("regel-name"), { target: { value: "Newsletter" } });
    await fireEvent.input(screen.getByLabelText("Text zu Bedingung 1"), { target: { value: "news" } });
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    await waitFor(() => expect(api.rulesSave).toHaveBeenCalled());
    expect(gesendet().accountId).toBeUndefined();
    expect(gesendet().conditions).toEqual([{ field: "from", value: "news" }]);
  });

  it("Konto-Bedingung wählen grenzt ein", async () => {
    render(RulesSettings);
    await fireEvent.input(await screen.findByTestId("regel-name"), { target: { value: "Nur Bob" } });
    await fireEvent.input(screen.getByLabelText("Text zu Bedingung 1"), { target: { value: "x" } });
    await fireEvent.click(screen.getByRole("button", { name: "+ Bedingung" }));
    await fireEvent.change(screen.getByLabelText("Bedingung 2"), { target: { value: "account" } });
    await fireEvent.change(screen.getByLabelText("Konto zu Bedingung 2"), { target: { value: "b" } });
    expect(screen.getByTestId("regel-konten").textContent).toContain("Bob");
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    await waitFor(() => expect(api.rulesSave).toHaveBeenCalled());
    expect(gesendet().conditions).toEqual([
      { field: "from", value: "x" },
      { field: "account", value: "b" },
    ]);
  });

  it("Zielordner setzt genau sein Konto, Ordner nach Konto gruppiert", async () => {
    render(RulesSettings);
    await fireEvent.input(await screen.findByTestId("regel-name"), { target: { value: "Ablage" } });
    await fireEvent.input(screen.getByLabelText("Text zu Bedingung 1"), { target: { value: "x" } });
    await fireEvent.change(screen.getByLabelText("Aktion 1"), { target: { value: "move" } });
    const ziel = screen.getByLabelText("Zielordner zu Aktion 1");
    const gruppen = [...ziel.querySelectorAll("optgroup")].map((g) => g.label);
    expect(gruppen).toEqual(["Alice", "Bob"]);
    await fireEvent.change(ziel, { target: { value: "14" } });
    expect(screen.getByTestId("verschieben-hinweis")).toBeTruthy();
    expect(screen.getByTestId("regel-konten").textContent).toContain("Bob");
    expect((screen.getByLabelText("Konto zu Bedingung 1") as HTMLSelectElement).value).toBe("b");
    await fireEvent.click(screen.getByTestId("regel-speichern"));
    await waitFor(() => expect(api.rulesSave).toHaveBeenCalled());
    expect(gesendet().conditions).toEqual([
      { field: "account", value: "b" },
      { field: "from", value: "x" },
    ]);
    expect(gesendet().actions).toEqual([{ kind: "move", folderId: 14 }]);
  });

  it("anwenden ohne Konto-Bedingung: Posteingänge aller Konten", async () => {
    regeln = [
      { id: "r1", name: "Alle", enabled: true, match: "all", conditions: [{ field: "subject", value: "x" }], actions: [{ kind: "markRead" }] },
      { id: "r2", name: "Nur Alice", enabled: true, match: "all", conditions: [{ field: "account", value: "a" }, { field: "subject", value: "y" }], actions: [{ kind: "markRead" }] },
    ];
    render(RulesSettings);
    const liste = await screen.findByRole("list", { name: "Regeln" });
    expect(await within(liste).findByText("Alle Konten")).toBeTruthy();
    expect(within(liste).getByText("Alice")).toBeTruthy();
    await fireEvent.click(await screen.findByTestId("regel-anwenden"));
    await waitFor(() => expect(api.rulesRun).toHaveBeenCalledTimes(2));
    expect(vi.mocked(api.rulesRun).mock.calls).toEqual([
      ["a", 1],
      ["b", 11],
    ]);
    expect((await screen.findByRole("status")).textContent).toContain("4 Nachrichten");
  });
});
