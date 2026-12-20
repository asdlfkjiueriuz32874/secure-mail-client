// #169: Markiert-Farbe, Kontextmenü (markieren, löschen), Symbole links
// neben dem Namen, Kalender-Überlappung, Relay festgelegt. Nur synthetische
// Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { layoutDay } from "./dayLayout";

let relayLocked = true;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    flagColorGet: vi.fn(async () => "orange"),
    flagColorSet: vi.fn(async (c: string) => c),
    relayGet: vi.fn(async () => ({
      enabled: true,
      url: "wss://relay.example.org/v1/tunnel",
      pin: "AA".repeat(32),
      hasToken: true,
      tokenStored: true,
      locked: relayLocked,
    })),
    relaySet: vi.fn(async () => ({ state: "connected", error: null, since: 3 })),
    relayForgetToken: vi.fn(async () => ({ state: "disconnected", error: "Relay-Token fehlt", since: 3 })),
    relayStatus: vi.fn(async () => ({ state: "connected", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    relayWipeLog: vi.fn(async () => []),
  };
});

import * as api from "./api";
import FlagColorSettings from "./FlagColorSettings.svelte";
import MessageList from "./MessageList.svelte";
import RelaySettings from "./RelaySettings.svelte";

const zeile = (id: number, subject: string, extra: Record<string, unknown> = {}) => ({
  id, subject, from: "Bob <bob@example.org>", date: null, seen: true, flagged: false, answered: false, forwarded: false,
  hasAttachments: false, size: 10, state: "ok" as const, preview: "", encrypted: false, labels: [] as string[],
  ...extra,
});

function liste(props: Record<string, unknown> = {}) {
  return render(MessageList, {
    title: "Posteingang", subtitle: "", selectedId: null, readerCollapsed: false, onopen: () => {}, ontogglereader: () => {},
    messages: [zeile(1, "Markiert", { flagged: true }), zeile(2, "Normal"), zeile(3, "Beantwortet", { answered: true, forwarded: true })],
    ...props,
  });
}
const row = (subject: string) => screen.getByText(subject).closest("li") as HTMLElement;

beforeEach(() => {
  relayLocked = true;
  vi.clearAllMocks();
  delete document.documentElement.dataset.flagColor;
});
afterEach(cleanup);

describe("Markierte Nachrichten farbig", () => {
  it("Zeile markierter Nachrichten trägt die Klasse für die Schriftfarbe", () => {
    liste();
    expect(row("Markiert").classList.contains("flagged")).toBe(true);
    expect(row("Normal").classList.contains("flagged")).toBe(false);
  });

  // #173 (Entscheidung Andreas 2026-12-20): Farbpunkte statt Auswahlliste;
  // gleiche Prüfungen über die Knöpfe mit aria-pressed.
  const gewaehlt = (g: HTMLElement) => g.querySelector<HTMLButtonElement>('button[aria-pressed="true"]')?.dataset.value;
  const punkt = (g: HTMLElement, v: string) => g.querySelector<HTMLButtonElement>(`button[data-value="${v}"]`)!;

  it("Einstellung: Auswahl speichert im Kern und setzt die Farbe an <html>", async () => {
    render(FlagColorSettings);
    const g = await screen.findByTestId("markiert-farbe");
    await waitFor(() => expect(gewaehlt(g)).toBe("orange"));
    expect(document.documentElement.dataset.flagColor).toBe("orange");
    expect([...g.querySelectorAll<HTMLButtonElement>("button")].map((b) => b.dataset.value)).toEqual(["red", "orange", "green", "blue", "purple", "none"]);
    await fireEvent.click(punkt(g, "blue"));
    await waitFor(() => expect(api.flagColorSet).toHaveBeenCalledWith("blue"));
    await waitFor(() => expect(document.documentElement.dataset.flagColor).toBe("blue"));
    expect(screen.getByTestId("markiert-beispiel").getAttribute("data-flag-sample")).toBe("blue");
  });

  it("Fehler beim Speichern: Anzeige bleibt beim bisherigen Wert", async () => {
    vi.mocked(api.flagColorSet).mockRejectedValueOnce("Gesperrt");
    render(FlagColorSettings);
    const g = await screen.findByTestId("markiert-farbe");
    await waitFor(() => expect(gewaehlt(g)).toBe("orange"));
    await fireEvent.click(punkt(g, "green"));
    expect((await screen.findByRole("alert")).textContent).toContain("Gesperrt");
    expect(gewaehlt(g)).toBe("orange");
    expect(document.documentElement.dataset.flagColor).toBe("orange");
  });
});

describe("Symbole links neben dem Namen", () => {
  it("Beantwortet und weitergeleitet stehen in der Namenszeile, nicht beim Betreff", () => {
    liste();
    const r = row("Beantwortet");
    const from = r.querySelector(".from") as HTMLElement;
    expect(within(from).getByTestId("beantwortet")).toBeTruthy();
    expect(within(from).getByTestId("weitergeleitet")).toBeTruthy();
    // Vor dem Namen.
    const name = from.querySelector(".from-text") as HTMLElement;
    expect(within(from).getByTestId("beantwortet").compareDocumentPosition(name) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect((r.querySelector(".subj") as HTMLElement).querySelector('[data-testid="beantwortet"]')).toBeNull();
  });
});

describe("Kontextmenü: markieren und löschen", () => {
  it("Rechtsklick: Markieren bzw. Markierung entfernen und Löschen", async () => {
    const flag = vi.fn();
    const del = vi.fn();
    liste({ onflag: flag, ondelete: del, onseen: () => {} });
    await fireEvent.contextMenu(row("Normal"));
    expect(screen.queryByTestId("ctx-markierung-entfernen")).toBeNull();
    await fireEvent.click(screen.getByTestId("ctx-markieren"));
    expect(flag).toHaveBeenCalledWith([2], true);
    expect(screen.queryByRole("menu")).toBeNull();

    await fireEvent.contextMenu(row("Markiert"));
    expect(screen.queryByTestId("ctx-markieren")).toBeNull();
    await fireEvent.click(screen.getByTestId("ctx-markierung-entfernen"));
    expect(flag).toHaveBeenCalledWith([1], false);

    await fireEvent.contextMenu(row("Normal"));
    await fireEvent.click(screen.getByTestId("ctx-loeschen"));
    expect(del).toHaveBeenCalledWith([2]);
  });

  it("ohne Löschfunktion kein Löschen im Menü; ganz ohne Aktionen kein Menü", async () => {
    liste({ onflag: () => {} });
    await fireEvent.contextMenu(row("Normal"));
    expect(screen.getByTestId("ctx-markieren")).toBeTruthy();
    expect(screen.queryByTestId("ctx-loeschen")).toBeNull();
    expect(screen.queryByTestId("ctx-gelesen")).toBeNull();
    cleanup();
    liste();
    await fireEvent.contextMenu(row("Normal"));
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("Kalender: nur Überlappende teilen sich die Breite", () => {
  const h = (hh: number, mm = 0) => hh * 3600 + mm * 60;
  it("Beispiel aus dem Wunsch: nur VOS Blocker und meetling halbiert", () => {
    const termine = [
      { name: "Wiederholung", start: h(9, 30), end: h(10) },
      { name: "VOS Blocker", start: h(10), end: h(15) },
      { name: "meetling", start: h(11), end: h(11, 30) },
      { name: "Wartungsfenster", start: h(15), end: h(17) },
      { name: "Weekly Update", start: h(17), end: h(18) },
    ];
    const p = layoutDay(termine, 0, 44);
    const by = (n: string) => p.find((x) => x.e.name === n)!;
    for (const n of ["Wiederholung", "Wartungsfenster", "Weekly Update"]) {
      expect(by(n).lanes, n).toBe(1);
      expect(by(n).lane, n).toBe(0);
    }
    expect(by("VOS Blocker").lanes).toBe(2);
    expect(by("meetling").lanes).toBe(2);
    expect(by("VOS Blocker").lane).not.toBe(by("meetling").lane);
  });

  it("Ketten von Überschneidungen bilden eine Gruppe; Spuren werden wiederverwendet", () => {
    const p = layoutDay(
      [
        { start: h(8), end: h(10) },
        { start: h(9), end: h(11) },
        { start: h(10), end: h(12) },
        { start: h(13), end: h(14) },
      ],
      0,
      44,
    );
    expect(p.map((x) => x.lanes)).toEqual([2, 2, 2, 1]);
    expect(p.map((x) => x.lane)).toEqual([0, 1, 0, 0]);
  });

  it("anliegende Termine überschneiden sich nicht; Termine über Mitternacht werden begrenzt", () => {
    const p = layoutDay(
      [
        { start: h(9), end: h(10) },
        { start: h(10), end: h(11) },
        { start: -3600, end: h(1) },
      ],
      0,
      44,
    );
    expect(p.every((x) => x.lanes === 1)).toBe(true);
    expect(p[0]!.top).toBe(0);
    expect(p[0]!.height).toBe(44);
  });
});

describe("Relay festgelegt (#169)", () => {
  it("Pin schreibgeschützt, Token entfernen nicht verfügbar, nur neues Token", async () => {
    render(RelaySettings);
    const pin = (await screen.findByTestId("relay-pin")) as HTMLInputElement;
    expect(pin.readOnly).toBe(true);
    const weg = screen.getByTestId("relay-token-entfernen");
    expect(weg.getAttribute("aria-disabled")).toBe("true");
    await fireEvent.click(weg);
    expect(api.relayForgetToken).not.toHaveBeenCalled();
    expect(screen.getByTestId("relay-festgelegt").textContent).toContain("Token nicht entfernen");
    // Ohne neues Token: nichts senden.
    await fireEvent.click(screen.getByTestId("relay-speichern"));
    expect((await screen.findByText(/Bitte ein neues Token angeben/)).textContent).toContain("bisherige bleibt aktiv");
    expect(api.relaySet).not.toHaveBeenCalled();
  });

  it("neues Token: geht zur Prüfung an den Kern; Ablehnung wird angezeigt", async () => {
    vi.mocked(api.relaySet).mockRejectedValueOnce("Der Relay hat das neue Token nicht bestätigt (Anmeldung). Das bisherige Token bleibt aktiv.");
    render(RelaySettings);
    const feld = (await screen.findByTestId("relay-token")) as HTMLInputElement;
    const neu = `t-${Math.random().toString(36).slice(2)}-${Date.now()}`;
    await fireEvent.input(feld, { target: { value: neu } });
    await fireEvent.click(screen.getByTestId("relay-speichern"));
    await waitFor(() =>
      expect(api.relaySet).toHaveBeenCalledWith({
        enabled: true,
        url: "wss://relay.example.org/v1/tunnel",
        pin: "AA".repeat(32),
        token: neu,
      }),
    );
    expect((await screen.findByText(/nicht bestätigt/)).textContent).toContain("bisherige Token bleibt aktiv");
  });

  it("nicht festgelegt: Token entfernen wie bisher", async () => {
    relayLocked = false;
    render(RelaySettings);
    const weg = await screen.findByTestId("relay-token-entfernen");
    expect(weg.getAttribute("aria-disabled")).toBeNull();
    await fireEvent.click(weg);
    await waitFor(() => expect(api.relayForgetToken).toHaveBeenCalled());
    expect((screen.getByTestId("relay-pin") as HTMLInputElement).readOnly).toBe(false);
  });
});
