// #173: Termin als Dialog über dem Kalender, Notiz immer als HTML (abgeschottet)
// mit der Linkliste darüber, lange Links gekürzt, Monatswechsel per Scrollen,
// Farbpunkte für markierte Nachrichten. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventView, HtmlView } from "./api";

const at = (d: number, h: number, m = 0) => Math.floor(new Date(2026, 11, d, h, m).getTime() / 1000);
const kalender = [{ id: 1, accountId: "d1", kind: "calendar", name: "Arbeit", color: "#0a64d8", enabled: true, count: 1, local: false, readonly: false }];
const langerLink = `https://meet.example.org/${"raum-".repeat(60)}ende?id=7`;
let termin: EventView;
const basis = (): EventView => ({
  summary: "Abstimmung", location: "Raum 2", allDay: false, start: at(4, 9), end: at(4, 10),
  startDate: null, endDate: null, recurring: false,
  description: `Einwahl: ${langerLink}`,
  // Nummer 1 ist keine Web-Adresse (z. B. mailto in der HTML-Fassung).
  links: ["", langerLink],
  htmlDescription: true,
});
const html = (): HtmlView => ({ url: "smc-html://localhost/abc", token: "abc", links: [], remoteImages: 0, loadedImages: 0 });

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    davListAccounts: vi.fn(async () => [{ id: "d1", name: "Kalender", url: "https://dav.example.org/", username: "alice", lastSync: null }]),
    davListCollections: vi.fn(async () => kalender),
    davEvents: vi.fn(async () => [
      { itemId: 7, collectionId: 1, title: "Abstimmung", location: "Raum 2", start: at(4, 9), end: at(4, 10), allDay: false, recurring: false, partial: false, conflict: false },
    ]),
    davItem: vi.fn(async (id: number) => ({ kind: "event", id, collectionId: 1, server: termin, mine: null, pending: null, pendingError: null })),
    davEventHtml: vi.fn(async () => html()),
    davOpenLink: vi.fn(async () => {}),
    davSetCollectionEnabled: vi.fn(async () => {}),
    onDavSync: vi.fn(async () => () => {}),
    calendarViewGet: vi.fn(async () => "month"),
    flagColorGet: vi.fn(async () => "orange"),
    flagColorSet: vi.fn(async (c: string) => c),
  };
});

import * as api from "./api";
import Calendar from "./Calendar.svelte";
import EventPanel from "./EventPanel.svelte";
import FlagColorSettings from "./FlagColorSettings.svelte";
import { wheelStepper } from "./monthWheel";

const now = () => new Date(2026, 11, 4, 8, 0);

beforeEach(() => {
  vi.clearAllMocks();
  termin = basis();
});
afterEach(() => {
  cleanup();
  delete document.documentElement.dataset.flagColor;
});

const panel = (onclose = () => {}) =>
  render(EventPanel, { itemId: 7, day: null, calendars: kalender as api.DavCollection[], onclose, onchanged: () => {} });

describe("Termin als Dialog", () => {
  it("öffnet als modaler Dialog über dem Kalender, nicht als Spalte", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    const d = await screen.findByRole("dialog", { name: "Termin" });
    expect(d.getAttribute("aria-modal")).toBe("true");
    expect(d.closest(".overlay")).toBeTruthy();
    // Bearbeiten und Schließen wie im Einstellungsdialog.
    expect(within(d).getByTestId("termin-bearbeiten")).toBeTruthy();
    expect(within(d).getByRole("button", { name: "Schließen" })).toBeTruthy();
    expect(document.querySelector(".calendar")!.classList.contains("withpanel")).toBe(false);
    await fireEvent.click(within(d).getByRole("button", { name: "Schließen" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("Esc schließt; Klick neben den Dialog schließt, Klick hinein nicht", async () => {
    const onclose = vi.fn();
    panel(onclose);
    const d = await screen.findByRole("dialog", { name: "Termin" });
    await fireEvent.pointerDown(d);
    await fireEvent.click(d);
    expect(onclose).not.toHaveBeenCalled();
    const overlay = d.closest(".overlay") as HTMLElement;
    await fireEvent.pointerDown(overlay);
    await fireEvent.click(overlay);
    expect(onclose).toHaveBeenCalledTimes(1);
    await fireEvent.keyDown(d, { key: "Escape" });
    expect(onclose).toHaveBeenCalledTimes(2);
  });

  it("beim Bearbeiten schließt ein Klick daneben nicht, Esc bricht nur das Bearbeiten ab", async () => {
    const onclose = vi.fn();
    panel(onclose);
    await fireEvent.click(await screen.findByTestId("termin-bearbeiten"));
    const d = screen.getByRole("dialog", { name: "Termin" });
    expect(screen.getByTestId("notiz-html-hinweis").textContent).toContain("formatiert");
    const overlay = d.closest(".overlay") as HTMLElement;
    await fireEvent.pointerDown(overlay);
    await fireEvent.click(overlay);
    await fireEvent.keyDown(d, { key: "Escape" });
    expect(onclose).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.getByTestId("termin-bearbeiten")).toBeTruthy());
  });
});

describe("Notiz als HTML", () => {
  it("abgeschotteter Rahmen ohne Freigaben, Linkliste darüber", async () => {
    panel();
    const frame = (await screen.findByTestId("termin-notiz-html")) as HTMLIFrameElement;
    expect(api.davEventHtml).toHaveBeenCalledWith(7);
    expect(frame.getAttribute("sandbox")).toBe("");
    expect(frame.getAttribute("src")).toBe("smc-html://localhost/abc");
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    const links = screen.getByTestId("termin-links");
    expect(links.compareDocumentPosition(frame) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // Kein Text-Duplikat neben der HTML-Ansicht.
    expect(screen.queryByTestId("termin-notiz-text")).toBeNull();
  });

  it("#190: derselbe Knopf bestätigt; Abbrechen öffnet nichts", async () => {
    panel();
    const knopf = await screen.findByTestId("termin-link-oeffnen");
    await fireEvent.click(knopf);
    expect(screen.getByTestId("termin-link-ja")).toBe(knopf);
    await waitFor(() => expect(document.activeElement).toBe(knopf));
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.getByTestId("termin-link-oeffnen")).toBe(knopf);
    await waitFor(() => expect(document.activeElement).toBe(knopf));
    expect(api.davOpenLink).not.toHaveBeenCalled();
  });

  it("Nummern wie im Dokument; leere Einträge fehlen in der Liste", async () => {
    panel();
    const ziele = await screen.findAllByTestId("termin-link-ziel");
    expect(ziele.map((z) => z.textContent)).toEqual([langerLink]);
    const li = ziele[0]!.closest("li")!;
    expect(li.querySelector(".num")!.textContent).toBe("[2]");
    // Gekürzt angezeigt, voller Link als Tooltip und in der Bestätigung.
    expect(ziele[0]!.getAttribute("title")).toBe(langerLink);
    await fireEvent.click(within(li).getByTestId("termin-link-oeffnen"));
    const bestaetigen = within(li).getByRole("group", { name: "Link öffnen bestätigen" });
    expect(bestaetigen.textContent).toContain(langerLink);
    await fireEvent.click(within(bestaetigen).getByTestId("termin-link-ja"));
    await waitFor(() => expect(api.davOpenLink).toHaveBeenCalledWith(7, 2));
  });

  it("scheitert die HTML-Ansicht, bleibt der reine Text", async () => {
    vi.mocked(api.davEventHtml).mockRejectedValueOnce("Gesperrt");
    panel();
    expect((await screen.findByTestId("termin-notiz-text")).textContent).toContain("Einwahl:");
    expect(screen.queryByTestId("termin-notiz-html")).toBeNull();
  });

  it("ohne Notiz keine Anfrage und kein Rahmen", async () => {
    termin = { ...basis(), description: "", links: [], htmlDescription: false };
    panel();
    await screen.findByTestId("termin-bearbeiten");
    expect(api.davEventHtml).not.toHaveBeenCalled();
    expect(screen.queryByTestId("termin-notiz-html")).toBeNull();
    expect(screen.queryByTestId("termin-links")).toBeNull();
  });
});

describe("Monat per Scrollen wechseln", () => {
  it("nach unten: nächster Monat, nach oben: vorheriger; Knöpfe bleiben", async () => {
    render(Calendar, { onmode: () => {}, now });
    expect(await screen.findByRole("heading", { name: "Dezember 2026" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Nächster Monat" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Vorheriger Monat" })).toBeTruthy();
    await fireEvent.wheel(screen.getByTestId("monat"), { deltaY: 120, deltaMode: 0 });
    expect(await screen.findByRole("heading", { name: "Januar 2027" })).toBeTruthy();
  });

  it("geöffneter Termin: Scrollen wechselt den Monat nicht", async () => {
    render(Calendar, { onmode: () => {}, now });
    await fireEvent.click(await screen.findByText("Abstimmung"));
    await screen.findByRole("dialog", { name: "Termin" });
    await fireEvent.wheel(screen.getByTestId("monat"), { deltaY: 120, deltaMode: 0 });
    expect(screen.getByRole("heading", { name: "Dezember 2026" })).toBeTruthy();
  });

  it("ein Schritt je Geste; Zoomen und waagrechte Gesten nie", () => {
    let t = 0;
    const step = wheelStepper({ now: () => t });
    // Trackpad: kleine Werte sammeln sich, Nachlauf bleibt ein Schritt.
    expect(step({ deltaX: 0, deltaY: 20, deltaMode: 0 })).toBe(0);
    t += 16;
    expect(step({ deltaX: 0, deltaY: 40, deltaMode: 0 })).toBe(1);
    for (let i = 0; i < 10; i++) {
      t += 16;
      expect(step({ deltaX: 0, deltaY: 30, deltaMode: 0 })).toBe(0);
    }
    // Nach einer Pause: neue Geste, nach oben.
    t += 400;
    expect(step({ deltaX: 0, deltaY: -3, deltaMode: 1 })).toBe(0);
    t += 16;
    expect(step({ deltaX: 0, deltaY: -3, deltaMode: 1 })).toBe(-1);
    t += 400;
    expect(step({ deltaX: 0, deltaY: 500, deltaMode: 0, ctrlKey: true })).toBe(0);
    t += 400;
    expect(step({ deltaX: 300, deltaY: 100, deltaMode: 0 })).toBe(0);
    // Mausrad mit Rasten im Abstand: je Raste ein Monat.
    t += 400;
    expect(step({ deltaX: 0, deltaY: 100, deltaMode: 0 })).toBe(1);
    t += 250;
    expect(step({ deltaX: 0, deltaY: 100, deltaMode: 0 })).toBe(1);
  });
});

describe("Farbpunkte für markierte Nachrichten", () => {
  it("Punkte statt Auswahlliste; Wahl speichert im Kern", async () => {
    render(FlagColorSettings);
    const gruppe = await screen.findByRole("group", { name: "Schriftfarbe in der Nachrichtenliste" });
    expect(gruppe.querySelector("select")).toBeNull();
    // Kein Optionsfeld: die Darstellungsseite hat nur die Erscheinungsbild-Wahl als Radios.
    expect(within(gruppe).queryAllByRole("radio")).toHaveLength(0);
    const punkte = within(gruppe).getAllByRole("button");
    expect(punkte.map((b) => b.dataset.value)).toEqual(["red", "orange", "green", "blue", "purple", "none"]);
    await waitFor(() => expect(within(gruppe).getByRole("button", { name: "Orange" }).getAttribute("aria-pressed")).toBe("true"));
    expect(within(gruppe).getByRole("button", { name: "Rot" }).getAttribute("aria-pressed")).toBe("false");
    await fireEvent.click(within(gruppe).getByRole("button", { name: "Blau" }));
    await waitFor(() => expect(api.flagColorSet).toHaveBeenCalledWith("blue"));
    await waitFor(() => expect(document.documentElement.dataset.flagColor).toBe("blue"));
    expect(within(gruppe).getByRole("button", { name: "Blau" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("markiert-beispiel").getAttribute("data-flag-sample")).toBe("blue");
  });

  it("Fehler beim Speichern: Auswahl bleibt beim bisherigen Wert", async () => {
    vi.mocked(api.flagColorSet).mockRejectedValueOnce("Gesperrt");
    render(FlagColorSettings);
    const gruppe = await screen.findByRole("group", { name: "Schriftfarbe in der Nachrichtenliste" });
    await waitFor(() => expect(within(gruppe).getByRole("button", { name: "Orange" }).getAttribute("aria-pressed")).toBe("true"));
    await fireEvent.click(within(gruppe).getByRole("button", { name: "Grün" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Gesperrt");
    expect(within(gruppe).getByRole("button", { name: "Orange" }).getAttribute("aria-pressed")).toBe("true");
    expect(within(gruppe).getByRole("button", { name: "Grün" }).getAttribute("aria-pressed")).toBe("false");
    expect(document.documentElement.dataset.flagColor).toBe("orange");
  });

  it("Pfeiltasten wandern zwischen den Punkten", async () => {
    render(FlagColorSettings);
    const gruppe = await screen.findByRole("group", { name: "Schriftfarbe in der Nachrichtenliste" });
    const rot = within(gruppe).getByRole("button", { name: "Rot" });
    rot.focus();
    await fireEvent.keyDown(rot, { key: "ArrowRight" });
    expect(document.activeElement).toBe(within(gruppe).getByRole("button", { name: "Orange" }));
    await fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(document.activeElement?.getAttribute("data-value")).toBe("none");
    await fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(rot);
  });
});
