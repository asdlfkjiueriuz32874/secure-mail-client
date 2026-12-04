// Etappe 17: abgeschottete HTML-Ansicht. Standard Text; HTML nur auf Wahl,
// im <iframe sandbox> ohne Freigaben; Links nur nach Anzeige des Ziels und
// Bestätigung; fremde Bilder nur auf Wunsch.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HtmlView, ReadResult } from "./api";
import MessageView from "./MessageView.svelte";

function result(extra: Partial<NonNullable<ReadResult["view"]>> = {}): ReadResult {
  return {
    state: "ok",
    view: {
      subject: "Angebot", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "",
      date: 1_796_200_000, text: "Textfassung", truncated: false, fromHtml: false, hasHtml: true,
      attachments: [], ...extra,
    },
  };
}

// Kennung zur Laufzeit erzeugt (keine fest kodierten Token im Code).
const TOKEN = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
const URL_ = `smc-html://localhost/${TOKEN}`;

const ansicht = (over: Partial<HtmlView> = {}): HtmlView => ({
  url: URL_,
  token: TOKEN,
  links: [
    { number: 1, href: "https://example.org/angebot?id=1", text: "Zum Angebot", mail: null },
    { number: 2, href: "mailto:bob@example.org", text: "Bob", mail: "bob@example.org" },
  ],
  remoteImages: 3,
  loadedImages: 0,
  ...over,
});

afterEach(cleanup);

describe("HTML-Ansicht", () => {
  it("Standard ist Text; HTML erst nach Wahl, im abgeschotteten Rahmen", async () => {
    const onHtml = vi.fn(async () => ansicht());
    render(MessageView, { result: result(), onHtml });
    expect(screen.getByTestId("body").textContent).toBe("Textfassung");
    expect(screen.getByTestId("ansicht-text").getAttribute("aria-checked")).toBe("true");
    expect(onHtml).not.toHaveBeenCalled();
    expect(document.querySelector("iframe")).toBeNull();

    await fireEvent.click(screen.getByTestId("ansicht-html"));
    expect(onHtml).toHaveBeenCalledWith(false);
    const f = (await screen.findByTestId("html-rahmen")) as HTMLIFrameElement;
    expect(f.getAttribute("sandbox")).toBe("");
    expect(f.getAttribute("src")).toBe(URL_);
    expect(f.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(f.hasAttribute("srcdoc")).toBe(false);
    expect(screen.queryByTestId("body")).toBeNull();
    expect(screen.getByTestId("html-status").textContent).toContain("3 fremde Bilder blockiert");
    // Zurück zum Text ohne neue Anfrage.
    await fireEvent.click(screen.getByTestId("ansicht-text"));
    expect(screen.getByTestId("body")).toBeTruthy();
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    expect(onHtml).toHaveBeenCalledTimes(1);
  });

  it("Bilder nur auf Wunsch", async () => {
    const onHtml = vi.fn(async (load: boolean) => ansicht(load ? { loadedImages: 3 } : {}));
    render(MessageView, { result: result(), onHtml });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    await fireEvent.click(await screen.findByTestId("bilder-laden"));
    expect(onHtml).toHaveBeenLastCalledWith(true);
    await waitFor(() => expect(screen.queryByTestId("bilder-laden")).toBeNull());
    expect(screen.getByTestId("html-status").textContent).toContain("auf Wunsch geladen");
  });

  it("Link: Ziel sichtbar, öffnen erst nach Bestätigung, nur über Kennung und Nummer", async () => {
    const onOpenLink = vi.fn(async () => {});
    const onWriteTo = vi.fn();
    render(MessageView, { result: result(), onHtml: async () => ansicht(), onOpenLink, onWriteTo });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    const liste = await screen.findByTestId("html-links");
    expect(liste.textContent).toContain("https://example.org/angebot?id=1");
    expect(liste.textContent).toContain("Zum Angebot");
    await fireEvent.click(screen.getByTestId("link-oeffnen"));
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(liste.textContent).toContain("Im Browser öffnen: https://example.org/angebot?id=1");
    await fireEvent.click(screen.getByTestId("link-oeffnen-ja"));
    expect(onOpenLink).toHaveBeenCalledWith(TOKEN, 1);
    // mailto öffnet das Schreibfenster, nicht den Browser.
    await fireEvent.click(screen.getByRole("button", { name: "E-Mail an bob@example.org …" }));
    expect(onWriteTo).toHaveBeenCalledWith("bob@example.org");
    expect(onOpenLink).toHaveBeenCalledTimes(1);
  });

  it("Fehler: bleibt beim Text mit Meldung", async () => {
    render(MessageView, { result: result(), onHtml: async () => Promise.reject("Die Nachricht ist zu groß.") });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    expect((await screen.findByRole("alert")).textContent).toContain("zu groß");
    expect(screen.getByTestId("body")).toBeTruthy();
    expect(document.querySelector("iframe")).toBeNull();
  });

  it("Andere Nachricht: wieder Text", async () => {
    const onHtml = vi.fn(async () => ansicht());
    const r = render(MessageView, { result: result(), onHtml });
    await fireEvent.click(screen.getByTestId("ansicht-html"));
    await screen.findByTestId("html-rahmen");
    await r.rerender({ result: result({ subject: "Nächste" }), onHtml });
    expect(document.querySelector("iframe")).toBeNull();
    expect(screen.getByTestId("ansicht-text").getAttribute("aria-checked")).toBe("true");
  });

  it("Ohne HTML-Fassung oder bei Entschlüsselungsfehler keine Umschaltung", () => {
    render(MessageView, { result: result({ hasHtml: false }), onHtml: async () => ansicht() });
    expect(screen.queryByTestId("ansicht-html")).toBeNull();
    cleanup();
    render(MessageView, {
      result: { ...result(), crypto: { encrypted: true, decryptError: "Kein Schlüssel.", signatures: [], protectedSubject: false, inlinePgp: false } },
      onHtml: async () => ansicht(),
    });
    expect(screen.queryByTestId("ansicht-html")).toBeNull();
  });
});
