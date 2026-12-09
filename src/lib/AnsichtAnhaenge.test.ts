// #152 (Feature 43): Anhangsleiste oberhalb des Inhalts, nach Kopf und
// Labels; nur der Inhalt scrollt. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import type { HtmlView, ReadResult } from "./api";
import MessageView from "./MessageView.svelte";

const anhaenge = [
  { index: 0, name: "Rechnung.pdf", mime: "application/pdf", size: 2048 },
  { index: 1, name: "Termin.ics", mime: "text/calendar", size: 512 },
];

function result(extra: Partial<NonNullable<ReadResult["view"]>> = {}): ReadResult {
  return {
    state: "ok",
    view: {
      subject: "Unterlagen", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "",
      date: 1_796_200_000, text: "Zeile\n".repeat(200), truncated: false, fromHtml: false, hasHtml: true,
      attachments: anhaenge, ...extra,
    },
  };
}

const TOKEN = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
const ansicht = (n: number): HtmlView => ({
  url: `smc-html://localhost/${TOKEN}`,
  token: TOKEN,
  links: Array.from({ length: n }, (_, i) => ({ number: i + 1, href: `https://example.org/${i}`, text: `L${i}`, mail: null })),
  remoteImages: 0,
  loadedImages: 0,
});

// a steht im Dokument vor b.
const vor = (a: Element, b: Element) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;

afterEach(cleanup);

describe("Ansicht: Anhänge über dem Inhalt", () => {
  it("Reihenfolge: Kopf und Labels, Betreff, Anhänge, Inhalt", () => {
    render(MessageView, {
      result: result(),
      onExport: async () => ({ saved: true, path: null }),
      labels: [{ keyword: "wichtig", name: "Wichtig", color: null }],
    });
    const leiste = screen.getByTestId("anhangsleiste");
    const inhalt = screen.getByTestId("inhalt");
    expect(vor(screen.getByTestId("nachricht-labels"), leiste)).toBe(true);
    expect(vor(screen.getByRole("heading", { level: 1, name: "Unterlagen" }), leiste)).toBe(true);
    expect(vor(leiste, inhalt)).toBe(true);
    // Der Text liegt im einzigen scrollenden Bereich; die Leiste nicht.
    expect(inhalt.contains(screen.getByTestId("body"))).toBe(true);
    expect(inhalt.contains(leiste)).toBe(false);
    expect(leiste.textContent).toContain("Rechnung.pdf");
    expect(leiste.textContent).toContain("Termin.ics");
  });

  it("Speichern bleibt mit Bestätigung, per Tastatur erreichbar", async () => {
    let gespeichert = -1;
    render(MessageView, {
      result: result(),
      onExport: async (i: number) => {
        gespeichert = i;
        return { saved: true, path: null };
      },
    });
    const knopf = screen.getAllByRole("button", { name: "Speichern …" })[0]!;
    knopf.focus();
    expect(document.activeElement).toBe(knopf);
    await fireEvent.click(knopf);
    expect(gespeichert).toBe(-1);
    expect(screen.getByRole("alertdialog", { name: "Anhang speichern" }).textContent).toContain("nicht auf Schadsoftware geprüft");
  });

  it("ohne Anhänge: keine Leiste", () => {
    render(MessageView, { result: result({ attachments: [] }) });
    expect(screen.queryByTestId("anhangsleiste")).toBeNull();
    expect(screen.getByTestId("inhalt")).toBeTruthy();
  });

  it("HTML: Rahmen füllt den Inhaltsbereich, Links stehen darüber (viele zugeklappt)", async () => {
    render(MessageView, { result: result(), onHtml: async () => ansicht(5) });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    const rahmen = await screen.findByTestId("html-rahmen");
    const inhalt = screen.getByTestId("inhalt");
    expect(inhalt.contains(rahmen)).toBe(true);
    const links = screen.getByTestId("html-links") as HTMLDetailsElement;
    expect(vor(screen.getByTestId("anhangsleiste"), links)).toBe(true);
    expect(vor(links, inhalt)).toBe(true);
    expect(inhalt.contains(links)).toBe(false);
    expect(links.open).toBe(false);
    expect(links.querySelector("summary")!.textContent).toContain("(5)");
  });

  it("HTML mit wenigen Links: aufgeklappt", async () => {
    render(MessageView, { result: result(), onHtml: async () => ansicht(2) });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    await screen.findByTestId("html-rahmen");
    expect((screen.getByTestId("html-links") as HTMLDetailsElement).open).toBe(true);
  });
});
