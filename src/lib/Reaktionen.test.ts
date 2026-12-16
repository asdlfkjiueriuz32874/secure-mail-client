// #165: Reaktionen wie in Outlook. Anzeige an der Nachricht, feste Auswahl,
// Senden über den Kern; ohne Erlaubnis kein Knopf. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import { REACTIONS, type ReadResult, type Reaction } from "./api";
import MessageView from "./MessageView.svelte";
import Reaktionen from "./Reaktionen.svelte";

afterEach(cleanup);

const r = (emoji: string, from: string, extra: Partial<Reaction> = {}): Reaction => ({
  emoji,
  from,
  own: false,
  pending: false,
  date: 1_797_000_000,
  ...extra,
});

function result(extra: Partial<ReadResult> = {}): ReadResult {
  return {
    state: "ok",
    view: {
      subject: "Frage", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "",
      date: 1_797_000_000, text: "Text", truncated: false, fromHtml: false, hasHtml: false, attachments: [],
    },
    ...extra,
  };
}

describe("Reaktionen", () => {
  it("fasst gleiche Emoji zusammen und nennt die Absender", () => {
    render(Reaktionen, {
      items: [
        r("👍", "Carol <carol@example.org>"),
        r("👍", "dave@example.org"),
        r("❤️", "alice@example.org", { own: true }),
      ],
      allowed: false,
    });
    expect(screen.getAllByTestId("reaktion")).toHaveLength(2);
    const [eins, zwei] = screen.getAllByTestId("reaktion") as [HTMLElement, HTMLElement];
    expect(eins.textContent).toContain("👍");
    expect(eins.textContent).toContain("2");
    expect(eins.textContent).toContain("Gefällt mir von Carol, dave@example.org");
    expect(zwei.textContent).toContain("Herz von Du");
    expect(zwei.classList.contains("own")).toBe(true);
    // Ohne Erlaubnis kein Knopf.
    expect(screen.queryByTestId("reagieren")).toBeNull();
  });

  it("zeigt nichts, wenn es weder Reaktionen noch eine Erlaubnis gibt", () => {
    render(Reaktionen, { items: [], allowed: false, onReact: async () => {} });
    expect(screen.queryByTestId("reaktionen")).toBeNull();
  });

  it("feste Auswahl, eigene Wahl markiert, Senden schließt die Auswahl", async () => {
    const gesendet: string[] = [];
    render(Reaktionen, {
      items: [r("🎉", "alice@example.org", { own: true })],
      allowed: true,
      onReact: async (e: string) => void gesendet.push(e),
    });
    const knopf = screen.getByRole("button", { name: "Reagieren" });
    expect(knopf.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(knopf);
    expect(knopf.getAttribute("aria-expanded")).toBe("true");
    const wahl = screen.getAllByTestId("reaktion-wahl");
    expect(wahl.map((b) => b.textContent)).toEqual(REACTIONS.map((x) => x.emoji));
    expect(screen.getByRole("button", { name: "Feiern" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "Herz" }).getAttribute("aria-pressed")).toBe("false");
    await fireEvent.click(screen.getByRole("button", { name: "Herz" }));
    await waitFor(() => expect(gesendet).toEqual(["❤️"]));
    await waitFor(() => expect(screen.queryByTestId("reaktion-auswahl")).toBeNull());
    expect(document.activeElement).toBe(knopf);
  });

  it("Escape schließt die Auswahl ohne zu senden", async () => {
    const gesendet: string[] = [];
    render(Reaktionen, { items: [], allowed: true, onReact: async (e: string) => void gesendet.push(e) });
    await fireEvent.click(screen.getByRole("button", { name: "Reagieren" }));
    await fireEvent.keyDown(screen.getByTestId("reaktion-auswahl"), { key: "Escape" });
    expect(screen.queryByTestId("reaktion-auswahl")).toBeNull();
    expect(gesendet).toEqual([]);
  });

  it("Fehler des Kerns wird angezeigt, die Auswahl bleibt offen", async () => {
    render(Reaktionen, {
      items: [],
      allowed: true,
      onReact: async () => {
        throw "Auf diese Nachricht kann nicht reagiert werden.";
      },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Reagieren" }));
    await fireEvent.click(screen.getByRole("button", { name: "Gefällt mir" }));
    expect((await screen.findByRole("alert")).textContent).toContain("nicht reagiert werden");
    expect(screen.getByTestId("reaktion-auswahl")).toBeTruthy();
  });

  it("eigene Reaktion vor der Annahme: „wird gesendet“", () => {
    render(Reaktionen, { items: [r("😮", "alice@example.org", { own: true, pending: true })], allowed: true });
    expect(screen.getByTestId("reaktion").textContent).toContain("wird gesendet");
  });

  /** Missbrauchsfall: Absendernamen sind fremde Eingabe und bleiben Text. */
  it("Absendernamen werden als Text gezeigt, nie als HTML", () => {
    render(Reaktionen, { items: [r("👍", "<img src=x onerror=alert(1)> <evil@example.org>")], allowed: false });
    const chip = screen.getByTestId("reaktion");
    expect(chip.querySelector("img")).toBeNull();
  });
});

describe("Reaktionen in der Leseansicht", () => {
  it("unter dem Betreff, mit Knopf, wenn erlaubt", () => {
    render(MessageView, {
      result: result(),
      reactions: { allowed: true, items: [r("👍", "Carol <carol@example.org>")] },
      onReact: async () => {},
    });
    const betreff = screen.getByRole("heading", { level: 1, name: "Frage" });
    const leiste = screen.getByTestId("reaktionen");
    expect(betreff.compareDocumentPosition(leiste) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reagieren" })).toBeTruthy();
  });

  it("bei Entschlüsselungsfehler kein Knopf, vorhandene Reaktionen bleiben sichtbar", () => {
    render(MessageView, {
      result: result({
        crypto: {
          encrypted: true, decryptError: "Entschlüsselung fehlgeschlagen.", signatures: [], protectedSubject: false,
          inlinePgp: false, inlineOutside: false,
        } as ReadResult["crypto"],
      }),
      reactions: { allowed: true, items: [r("👍", "Carol <carol@example.org>")] },
      onReact: async () => {},
    });
    expect(screen.getByTestId("reaktion")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Reagieren" })).toBeNull();
  });

  it("ohne Reaktionsdaten keine Leiste", () => {
    render(MessageView, { result: result() });
    expect(screen.queryByTestId("reaktionen")).toBeNull();
  });
});
