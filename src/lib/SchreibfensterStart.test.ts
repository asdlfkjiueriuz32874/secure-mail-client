// #163: Schreibfenster – freie Zeile über der Signatur, Cursor-Start (neue
// Nachricht im Feld „An“, Antwort im Text oben), Leiste auf der Feldlinie.
// Nur synthetische Adressen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async (_a: string, list: string[]) => ({
      canEncrypt: false,
      canSign: false,
      recipients: list.map((email) => ({ email, fingerprint: null, problem: "missing" })),
    })),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    sendMessage: vi.fn(async () => 1),
  };
});

import Compose from "./Compose.svelte";
import { emptyDraft, insertSignature } from "./format";

afterEach(cleanup);

const editor = () => screen.getByTestId("html-editor");
const absaetze = () => [...editor().children].map((e) => `${e.tagName}:${e.textContent}`);

describe("Neue Nachricht", () => {
  it("mit Signatur: freie erste Zeile, dann „-- “ und Signatur; Cursor im Feld „An“", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), body: insertSignature("", "Alice Beispiel\nTel. 0000") },
      onDone: () => {},
      onCancel: () => {},
    });
    await waitFor(() => expect(absaetze()[0]).toBe("P:"));
    expect(absaetze()[1]).toBe("P:-- Alice BeispielTel. 0000");
    expect(editor().children[1]!.innerHTML).toMatch(/^-- <br[^>]*>Alice Beispiel<br[^>]*>Tel\. 0000$/);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "An" })));
  });

  it("ohne Signatur: leeres Feld, Cursor im Feld „An“", async () => {
    render(Compose, { accountId: "a", initial: emptyDraft(), onDone: () => {}, onCancel: () => {} });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "An" })));
  });

  it("Weiterleitung (noch ohne Empfänger): Cursor im Feld „An“", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), subject: "Fwd: Angebot", forwardOf: 9, body: "\n\n---------- Weitergeleitete Nachricht ----------\nText" },
      onDone: () => {},
      onCancel: () => {},
    });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "An" })));
    expect(absaetze()[0]).toBe("P:");
  });
});

describe("Antwort", () => {
  it("Cursor oben im Text, darunter freie Zeile, Signatur und Zitat", async () => {
    render(Compose, {
      accountId: "a",
      initial: {
        ...emptyDraft(),
        to: "bob@example.org",
        subject: "Re: Frage",
        replyTo: 5,
        body: insertSignature("\n\nBob schrieb:\n> Hallo", "Alice"),
      },
      onDone: () => {},
      onCancel: () => {},
    });
    await waitFor(() => expect(document.activeElement).toBe(editor()));
    const a = absaetze();
    expect(a[0]).toBe("P:");
    expect(a[1]).toBe("P:-- Alice");
    expect(a).toContain("BLOCKQUOTE:Hallo");
    expect(a.indexOf("BLOCKQUOTE:Hallo")).toBeGreaterThan(1);
    // Cursor steht in der freien ersten Zeile.
    const sel = window.getSelection();
    expect(sel?.anchorNode === editor().children[0] || editor().children[0]!.contains(sel!.anchorNode)).toBe(true);
  });

  it("Nur-Text-Entwurf mit Empfänger: Cursor am Anfang des Textfelds", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org", draftId: 3, html: null, body: "\n\n-- \nAlice" },
      onDone: () => {},
      onCancel: () => {},
    });
    const t = (await screen.findByTestId("text-eingabe")) as HTMLTextAreaElement;
    await waitFor(() => expect(document.activeElement).toBe(t));
    expect(t.selectionStart).toBe(0);
    expect(t.value).toBe("\n\n-- \nAlice");
  });

  it("Umschalten auf „Nur Text“ setzt den Cursor nicht neu", async () => {
    render(Compose, { accountId: "a", initial: emptyDraft(), onDone: () => {}, onCancel: () => {} });
    const an = screen.getByRole("combobox", { name: "An" });
    await waitFor(() => expect(document.activeElement).toBe(an));
    const betreff = screen.getByTestId("betreff");
    betreff.focus();
    await fireEvent.click(screen.getByTestId("nur-text"));
    await screen.findByTestId("text-eingabe");
    expect(document.activeElement).not.toBe(screen.getByTestId("text-eingabe"));
  });
});

describe("Formatierungsleiste", () => {
  it("liegt vor dem Textbereich im Rahmen des Felds", async () => {
    render(Compose, { accountId: "a", initial: emptyDraft(), onDone: () => {}, onCancel: () => {} });
    const leiste = screen.getByRole("toolbar", { name: "Formatierung" });
    const rahmen = leiste.parentElement!;
    expect(rahmen.classList.contains("wrap")).toBe(true);
    expect(rahmen.firstElementChild).toBe(leiste);
    expect(rahmen.contains(editor())).toBe(true);
  });
});
