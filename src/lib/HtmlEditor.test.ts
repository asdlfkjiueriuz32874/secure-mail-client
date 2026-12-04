// Etappe 11: WYSIWYG-Editor (TipTap) im Schreibfenster: Werkzeugleiste,
// Links nur mit erlaubten Adressen, HTML als Standard mit „Nur Text“ je
// Nachricht, Zitat als Blockzitat. Bereinigt wird verbindlich im Kern
// (Rust-Tests in html.rs und tests/html_senden.rs).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async () => ({
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: "A".repeat(40), problem: null }],
    })),
    sendMessage: vi.fn(async () => 1),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    deleteDraft: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import HtmlEditor from "./HtmlEditor.svelte";
import { allowedHref, emptyDraft, normalizeHref, textToHtml } from "./format";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Hilfsfunktionen", () => {
  it("Text wird zu maskiertem HTML, Zitate zu Blockzitaten", () => {
    expect(textToHtml("")).toBe("<p></p>");
    expect(textToHtml("a <b>&\nb\n\nc")).toBe("<p>a &lt;b&gt;&amp;<br>b</p><p>c</p>");
    expect(textToHtml("Am 1. schrieb Bob:\n> eins\n> > tiefer\n> zwei")).toBe(
      "<p>Am 1. schrieb Bob:</p><blockquote><p>eins</p><blockquote><p>tiefer</p></blockquote><p>zwei</p></blockquote>",
    );
    expect(textToHtml('<script>alert("x")</script>')).not.toContain("<script");
  });

  it("Links nur mit http, https oder mailto", () => {
    expect(allowedHref("https://example.org/a")).toBe(true);
    expect(allowedHref("mailto:bob@example.org")).toBe(true);
    for (const bad of ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "/relativ", "https://", "ftp://example.org"]) {
      expect(allowedHref(bad)).toBe(false);
    }
    expect(normalizeHref("example.org")).toBe("https://example.org");
    expect(normalizeHref("bob@example.org")).toBe("mailto:bob@example.org");
    expect(normalizeHref("javascript:alert(1)")).toBe("javascript:alert(1)");
  });
});

describe("HtmlEditor", () => {
  it("Werkzeugleiste mit Rollen, Zuständen und Pfeiltasten", async () => {
    const onchange = vi.fn();
    render(HtmlEditor, { content: "<p>Hallo</p><blockquote><p>Zitat</p></blockquote>", onchange });
    const bar = screen.getByRole("toolbar", { name: "Formatierung" });
    for (const name of ["Fett", "Kursiv", "Unterstrichen", "Überschrift", "Aufzählung", "Nummerierte Liste", "Zitat", "Link", "Rückgängig", "Wiederholen"]) {
      expect(screen.getByRole("button", { name })).toBeTruthy();
    }
    await waitFor(() => expect(onchange).toHaveBeenCalled());
    const [html, text] = onchange.mock.calls.at(-1)!;
    expect(html).toContain("<blockquote><p>Zitat</p></blockquote>");
    expect(text).toContain("Zitat");
    // Nur ein Knopf per Tab erreichbar; Pfeiltasten wandern.
    const fett = screen.getByRole("button", { name: "Fett" });
    expect(fett.tabIndex).toBe(0);
    expect(screen.getByRole("button", { name: "Kursiv" }).tabIndex).toBe(-1);
    fett.focus();
    await fireEvent.keyDown(bar, { key: "ArrowRight" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Kursiv" }));
    await fireEvent.keyDown(bar, { key: "End" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Wiederholen" }));
    // Ohne Änderung nichts rückgängig zu machen.
    expect(screen.getByRole("button", { name: "Rückgängig" }).getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByRole("button", { name: "Fett" }).getAttribute("aria-pressed")).toBe("false");
  });

  it("eingefügtes Skript wird nicht übernommen", async () => {
    const onchange = vi.fn();
    render(HtmlEditor, {
      content: '<p onclick="x()">a<script>alert(1)</script><img src="https://tracker.example.org/p.gif"><a href="javascript:alert(2)">j</a></p>',
      onchange,
    });
    await waitFor(() => expect(onchange).toHaveBeenCalled());
    const [html] = onchange.mock.calls.at(-1)!;
    expect(html).not.toMatch(/script|onclick|<img|javascript:/);
  });

  it("Link: unzulässige Adresse abgelehnt, erlaubte übernommen", async () => {
    render(HtmlEditor, { content: "<p>Seite</p>", onchange: () => {} });
    await fireEvent.click(screen.getByRole("button", { name: "Link" }));
    const input = screen.getByTestId("link-adresse");
    await fireEvent.input(input, { target: { value: "javascript:alert(1)" } });
    await fireEvent.submit(screen.getByTestId("link-form"));
    expect(screen.getByRole("alert").textContent).toContain("https://");
    await fireEvent.input(input, { target: { value: "example.org" } });
    await fireEvent.submit(screen.getByTestId("link-form"));
    expect(screen.queryByTestId("link-form")).toBeNull();
  });
});

describe("Schreibfenster mit HTML", () => {
  it("HTML ist Standard; Antwortzitat als Blockzitat; Senden mit HTML", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org", subject: "Re: x", body: "\n\nAm 1. schrieb Bob:\n> <b>Zitat</b>", replyTo: 9 },
      onDone: () => {},
      onCancel: () => {},
    });
    expect(screen.getByTestId("html-editor")).toBeTruthy();
    expect((screen.getByTestId("nur-text") as HTMLInputElement).checked).toBe(false);
    const send = screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    await fireEvent.click(send);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    const d = vi.mocked(api.sendMessage).mock.calls[0]![1];
    expect(d.html).toContain("<blockquote><p>&lt;b&gt;Zitat&lt;/b&gt;</p></blockquote>");
    expect(d.html).toMatch(/^<p><\/p>/);
    expect(d.replyTo).toBe(9);
  });

  it("„Nur Text“ je Nachricht: sendet ohne HTML, zurück übernimmt den Text", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org", body: "Zeile eins" },
      onDone: () => {},
      onCancel: () => {},
    });
    await fireEvent.click(screen.getByTestId("nur-text"));
    const ta = screen.getByTestId("text-eingabe") as HTMLTextAreaElement;
    expect(ta.value).toBe("Zeile eins");
    await fireEvent.input(ta, { target: { value: "Zeile eins\n> zitiert" } });
    // Wieder HTML: Text wird übernommen, Zitat als Blockzitat.
    await fireEvent.click(screen.getByTestId("nur-text"));
    await waitFor(() => expect(screen.getByTestId("html-editor").innerHTML).toContain("<blockquote>"));
    await fireEvent.click(screen.getByTestId("nur-text"));
    const send = screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    await fireEvent.click(send);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ html: null });
  });

  it("fortgesetzter HTML-Entwurf öffnet im Editor", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org", body: "fett", draftId: 3, encrypt: true, sign: true, html: "<p><strong>fett</strong></p>" },
      onDone: () => {},
      onCancel: () => {},
    });
    await waitFor(() => expect(screen.getByTestId("html-editor").innerHTML).toContain("<strong>fett</strong>"));
  });
});
