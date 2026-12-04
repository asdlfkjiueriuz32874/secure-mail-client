// Kontakte: Liste mit Filter, Ansicht, Mail schreiben, Anlegen,
// Konflikt; Einstellungen für DAV-Konten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Privat", url: "https://dav.example.org/", username: "alice", lastSync: null, syncMinutes: 10 }]),
    davSetSyncInterval: vi.fn(async () => {}),
    davListCollections: vi.fn(async () => [
      { id: 2, accountId: "d1", kind: "addressbook", name: "Kontakte", color: null, enabled: true, count: 2 },
    ]),
    davContacts: vi.fn(async () => [
      { id: 5, collectionId: 2, name: "Bob Beispiel", subtitle: "bob@example.org", conflict: false },
      { id: 6, collectionId: 2, name: "Carol Muster", subtitle: "Muster AG", conflict: true },
    ]),
    davItem: vi.fn(async (id: number) => {
      const v = (n: string) => ({
        fullName: n, given: n.split(" ")[0], family: n.split(" ")[1], org: "",
        emails: [{ kind: "work", value: "bob@example.org" }], phones: [{ kind: "cell", value: "+49 170 0000000" }], note: "",
      });
      return id === 6
        ? { kind: "contact", id, collectionId: 2, server: v("Carol Muster"), mine: v("Carol Neu") }
        : { kind: "contact", id, collectionId: 2, server: v("Bob Beispiel"), mine: null };
    }),
    davSaveContact: vi.fn(async () => ({ id: 7, outcome: "queued" })),
    davResolveConflict: vi.fn(async () => "sent"),
    davAddAccount: vi.fn(async () => {
      throw "Nur verschlüsselte Verbindungen (https://) sind erlaubt";
    }),
    onDavSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
  };
});

import * as api from "./api";
import Contacts from "./Contacts.svelte";
import DavAccounts from "./DavAccounts.svelte";

beforeEach(() => {
  vi.mocked(api.davSaveContact).mockClear();
});
afterEach(cleanup);

describe("Kontakte", () => {
  it("Liste, Filter und Ansicht mit Mail-Knopf", async () => {
    const oncompose = vi.fn();
    render(Contacts, { onmode: () => {}, oncompose });
    expect(await screen.findByText("Bob Beispiel")).toBeTruthy();
    expect(screen.getByText("2 Kontakte")).toBeTruthy();
    await fireEvent.input(screen.getByPlaceholderText("Suchen"), { target: { value: "muster" } });
    expect(screen.queryByText("Bob Beispiel")).toBeNull();
    await fireEvent.input(screen.getByPlaceholderText("Suchen"), { target: { value: "" } });
    await fireEvent.click(screen.getByText("Bob Beispiel"));
    expect(await screen.findByText("+49 170 0000000")).toBeTruthy();
    expect(screen.getByText("Arbeit")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "E-Mail an bob@example.org schreiben" }));
    expect(oncompose).toHaveBeenCalledWith("bob@example.org");
  });

  it("Konflikt zeigt beide Fassungen; Bearbeiten gesperrt", async () => {
    render(Contacts, { onmode: () => {} });
    await fireEvent.click(await screen.findByText("Carol Muster"));
    expect(await screen.findByText("Carol Neu")).toBeTruthy();
    expect(screen.getByTestId("kontakt-bearbeiten").getAttribute("aria-disabled")).toBe("true");
    await fireEvent.click(screen.getByRole("button", { name: "Serverfassung behalten" }));
    expect(api.davResolveConflict).toHaveBeenCalledWith(6, false);
  });

  it("neuer Kontakt: leere Einträge werden nicht gesendet", async () => {
    render(Contacts, { onmode: () => {} });
    await screen.findByText("Bob Beispiel");
    await fireEvent.click(screen.getByTestId("neu"));
    await fireEvent.submit(screen.getByTestId("vorname").closest("form")!);
    expect(await screen.findByText(/Namen oder eine Organisation/)).toBeTruthy();
    await fireEvent.input(screen.getByTestId("vorname"), { target: { value: "Dora" } });
    await fireEvent.submit(screen.getByTestId("vorname").closest("form")!);
    await waitFor(() => expect(api.davSaveContact).toHaveBeenCalled());
    const [coll, id, c] = vi.mocked(api.davSaveContact).mock.calls[0]!;
    expect(coll).toBe(2);
    expect(id).toBeNull();
    expect(c.given).toBe("Dora");
    expect(c.emails).toEqual([]);
    expect(await screen.findByText(/vorgemerkt und wird automatisch gesendet/)).toBeTruthy();
  });
});

describe("DAV-Konten in den Einstellungen", () => {
  it("zeigt Konto und Sammlungen; Fehler beim Anlegen sichtbar, Passwort geleert", async () => {
    render(DavAccounts);
    expect(await screen.findByText("https://dav.example.org/")).toBeTruthy();
    expect(screen.getByText(/Adressbuch, 2/)).toBeTruthy();
    await fireEvent.click(screen.getByTestId("dav-neu"));
    await fireEvent.input(screen.getByTestId("dav-name"), { target: { value: "Test" } });
    await fireEvent.input(screen.getByTestId("dav-url"), { target: { value: "http://dav.example.org" } });
    await fireEvent.input(screen.getByTestId("dav-benutzer"), { target: { value: "alice" } });
    await fireEvent.input(screen.getByTestId("dav-passwort"), { target: { value: "x" } });
    await fireEvent.submit(screen.getByTestId("dav-name").closest("form")!);
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("https://");
    expect((screen.getByTestId("dav-passwort") as HTMLInputElement).value).toBe("");
  });

  it("Abgleich-Takt wählbar", async () => {
    render(DavAccounts);
    const sel = (await screen.findByTestId("dav-takt")) as HTMLSelectElement;
    expect(sel.value).toBe("10");
    expect([...sel.options].map((o) => o.textContent)).toEqual([
      "jede Minute", "alle 5 Minuten", "alle 10 Minuten", "alle 30 Minuten", "alle 60 Minuten",
    ]);
    await fireEvent.change(sel, { target: { value: "1" } });
    await waitFor(() => expect(api.davSetSyncInterval).toHaveBeenCalledWith("d1", 1));
  });
});
