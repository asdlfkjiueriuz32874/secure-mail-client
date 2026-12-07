// Feature 29: Farbe je Kalender/Adressbuch – Auswahl in den Einstellungen,
// Vorrang (Wahl > Server > Vorschlag), Anzeige in Kalender und Kontakten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const sammlungen = [
  { id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#ff0000", colorKey: null, enabled: true, count: 3, local: false, readonly: false },
  { id: 2, accountId: "d1", kind: "addressbook", name: "Firma", color: null, colorKey: "purple", enabled: true, count: 1, local: false, readonly: false },
];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [
      { id: "d1", name: "Beispiel", url: "https://dav.example.org/", username: "alice@example.org", lastSync: null, syncMinutes: 10, local: false, subscription: false },
    ]),
    davListCollections: vi.fn(async () => structuredClone(sammlungen)),
    davSetCollectionColor: vi.fn(async () => {}),
    davLocalGet: vi.fn(async () => false),
    listAccounts: vi.fn(async () => []),
    notifyPreferencesGet: vi.fn(async () => ({ defaultAlarm: null })),
    relayConfigManaged: vi.fn(async () => []),
    davContacts: vi.fn(async () => [{ id: 5, collectionId: 2, name: "Bob Beispiel", subtitle: "bob@example.org", conflict: false, pending: false }]),
    davItem: vi.fn(async (id: number) => ({
      kind: "contact",
      id,
      collectionId: 2,
      pending: null,
      pendingError: null,
      server: { fullName: "Bob Beispiel", given: "Bob", family: "Beispiel", org: "", emails: [], phones: [], note: "" },
      mine: null,
    })),
    onDavSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
  };
});

import * as api from "./api";
import DavAccounts from "./DavAccounts.svelte";
import Contacts from "./Contacts.svelte";
import { COLOR_KEYS, collectionColor, isColorKey, suggestedKey } from "./davcolors";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Farbe einer Sammlung", () => {
  it("Vorrang: Wahl auf diesem Gerät, dann Server, dann Vorschlag", () => {
    expect(collectionColor({ id: 1, color: "#ff0000", colorKey: "green" })).toBe("var(--cal-green)");
    expect(collectionColor({ id: 1, color: "#ff0000", colorKey: null })).toBe("#ff0000");
    expect(collectionColor({ id: 3, color: null })).toBe(`var(--cal-${suggestedKey(3)})`);
    expect(collectionColor(undefined)).toBe("var(--accent)");
  });

  it("nur Palettenwerte und #rrggbb vom Server werden übernommen", () => {
    // Unbekannter Schlüssel oder fremder CSS-Wert: Vorschlag statt Übernahme.
    expect(collectionColor({ id: 0, color: null, colorKey: "pink" })).toBe(`var(--cal-${suggestedKey(0)})`);
    expect(collectionColor({ id: 0, color: "red;background:url(x)", colorKey: null })).toBe(`var(--cal-${suggestedKey(0)})`);
    expect(collectionColor({ id: 0, color: "#fff", colorKey: null })).toBe(`var(--cal-${suggestedKey(0)})`);
    expect(isColorKey("graphite")).toBe(true);
    expect(isColorKey("var(--x)")).toBe(false);
    // Vorschlag verteilt sich über die Palette, auch für negative IDs.
    expect(new Set([0, 1, 2, 3, 4, 5, 6, 7].map(suggestedKey)).size).toBe(COLOR_KEYS.length);
    expect(COLOR_KEYS).toContain(suggestedKey(-3));
  });
});

describe("Einstellungen → Kalender & Kontakte", () => {
  it("Farbe je Kalender und Adressbuch wählen und zurücksetzen", async () => {
    render(DavAccounts);
    const pickers = await screen.findAllByTestId("farbwahl");
    expect(pickers.length).toBe(2);
    const arbeit = screen.getByRole("radiogroup", { name: "Farbe für Arbeit" });
    // Ausgangswert vorgewählt.
    expect((within(arbeit).getByRole("radio", { name: "Automatisch" }) as HTMLInputElement).checked).toBe(true);
    const firma = screen.getByRole("radiogroup", { name: "Farbe für Firma" });
    expect((within(firma).getByRole("radio", { name: "Lila" }) as HTMLInputElement).checked).toBe(true);

    await fireEvent.click(within(arbeit).getByRole("radio", { name: "Grün" }));
    expect(api.davSetCollectionColor).toHaveBeenCalledWith(1, "green");
    await waitFor(() => {
      const swatches = screen.getAllByTestId("sammlung-farbe");
      expect(swatches[0]!.getAttribute("style")).toContain("var(--cal-green)");
    });

    await fireEvent.click(within(firma).getByRole("radio", { name: "Automatisch" }));
    expect(api.davSetCollectionColor).toHaveBeenCalledWith(2, null);
  });

  it("Fehler beim Speichern wird angezeigt, Auswahl bleibt", async () => {
    vi.mocked(api.davSetCollectionColor).mockRejectedValueOnce("Ungültige Eingabe: Farbe ist nicht in der Palette");
    render(DavAccounts);
    const arbeit = await screen.findByRole("radiogroup", { name: "Farbe für Arbeit" });
    await fireEvent.click(within(arbeit).getByRole("radio", { name: "Blau" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Palette");
    expect(screen.getAllByTestId("sammlung-farbe")[0]!.getAttribute("style")).toContain("#ff0000");
  });
});

describe("Kontakte zeigen die Adressbuchfarbe", () => {
  it("in der Liste und im Detail", async () => {
    render(Contacts, { onmode: () => {}, oncompose: () => {} });
    await screen.findByText("Bob Beispiel");
    const dot = screen.getByTestId("kontakt-buchfarbe");
    expect(dot.getAttribute("style")).toContain("var(--cal-purple)");
    expect(dot.getAttribute("title")).toBe("Firma");
    await fireEvent.click(screen.getByText("Bob Beispiel"));
    const book = await screen.findByTestId("kontakt-adressbuch");
    expect(book.textContent).toContain("Firma");
    expect(book.querySelector(".swatch")!.getAttribute("style")).toContain("var(--cal-purple)");
  });
});
