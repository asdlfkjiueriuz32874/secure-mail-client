// #153: Anhänge kompakt mit Symbolknöpfen; Öffnen im Standardprogramm nur
// nach ausdrücklicher Bestätigung und nur für erlaubte Typen.
// #152: Beantwortet/Weitergeleitet in Liste (Pfeil) und Leseansicht (Text
// oberhalb von „Von“). Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type * as api from "./api";
import MessageList from "./MessageList.svelte";
import MessageView from "./MessageView.svelte";

function result(): api.ReadResult {
  return {
    state: "ok",
    view: {
      subject: "Unterlagen", from: "Bob <bob@example.org>", to: "alice@example.org", cc: "",
      date: 1_796_200_000, text: "Text", truncated: false, fromHtml: false, hasHtml: false,
      attachments: [
        { index: 0, name: "Rechnung.pdf", mime: "application/pdf", size: 2048, openable: true },
        { index: 1, name: "setup.exe", mime: "application/octet-stream", size: 4096, openable: false },
      ],
    },
  };
}

afterEach(cleanup);

describe("Anhang öffnen", () => {
  it("erst nach Bestätigung, mit Hinweis auf die Kopie", async () => {
    const onOpen = vi.fn(async () => {});
    render(MessageView, { result: result(), onOpen, onExport: async () => ({ saved: false, path: null }) });
    const karten = screen.getAllByTestId("anhang");
    const pdf = within(karten[0]!);
    // Symbolknöpfe mit zugänglichem Namen.
    expect(pdf.getByRole("button", { name: "Öffnen …" })).toBeTruthy();
    expect(pdf.getByRole("button", { name: "Speichern …" })).toBeTruthy();
    await fireEvent.click(pdf.getByTestId("anhang-oeffnen"));
    expect(onOpen).not.toHaveBeenCalled();
    const dlg = screen.getByRole("alertdialog", { name: "Anhang öffnen" });
    expect(dlg.textContent).toContain("nicht auf Schadsoftware geprüft");
    expect(dlg.textContent).toContain("beim Sperren und Beenden gelöscht");
    await fireEvent.click(within(dlg).getByRole("button", { name: "Abbrechen" }));
    expect(onOpen).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();

    await fireEvent.click(pdf.getByTestId("anhang-oeffnen"));
    await fireEvent.click(screen.getByTestId("anhang-oeffnen-ja"));
    expect(onOpen).toHaveBeenCalledWith(0);
    expect((await screen.findByRole("status")).textContent).toContain("geöffnet");
  });

  it("nicht erlaubter Typ: Öffnen gesperrt, Speichern möglich", async () => {
    const onOpen = vi.fn(async () => {});
    render(MessageView, { result: result(), onOpen, onExport: async () => ({ saved: false, path: null }) });
    const exe = within(screen.getAllByTestId("anhang")[1]!);
    const open = exe.getByTestId("anhang-oeffnen") as HTMLButtonElement;
    expect(open.disabled).toBe(true);
    expect(open.title).toContain("nur speichern");
    await fireEvent.click(open);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect((exe.getByTestId("anhang-speichern") as HTMLButtonElement).disabled).toBe(false);
  });

  it("Fehler des Kerns erscheint", async () => {
    const onOpen = vi.fn(async () => Promise.reject("Kein Programm zum Öffnen dieses Anhangs gefunden."));
    render(MessageView, { result: result(), onOpen });
    await fireEvent.click(screen.getAllByTestId("anhang-oeffnen")[0]!);
    await fireEvent.click(screen.getByTestId("anhang-oeffnen-ja"));
    expect((await screen.findByRole("alert")).textContent).toContain("Kein Programm");
  });

  it("ohne Öffnen-Funktion: kein Knopf", () => {
    render(MessageView, { result: result(), onExport: async () => ({ saved: false, path: null }) });
    expect(screen.queryByTestId("anhang-oeffnen")).toBeNull();
  });
});

describe("Beantwortet und weitergeleitet", () => {
  it("Leseansicht: Text oberhalb von „Von“", () => {
    render(MessageView, { result: result(), answered: true, forwarded: true });
    const m = screen.getByTestId("nachricht-markierung");
    expect(m.textContent).toContain("Beantwortet");
    expect(m.textContent).toContain("Weitergeleitet");
    const von = screen.getByText("Bob");
    expect(m.compareDocumentPosition(von) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("Leseansicht: ohne Markierung kein Text", () => {
    render(MessageView, { result: result() });
    expect(screen.queryByTestId("nachricht-markierung")).toBeNull();
  });

  it("Liste: Pfeil je Markierung", () => {
    const row = (id: number, answered: boolean, forwarded: boolean): api.MessageRow => ({
      id, subject: `Betreff ${id}`, from: `Bob <bob${id}@example.org>`, date: 1000 + id, seen: true, flagged: false,
      answered, forwarded, hasAttachments: false, size: 100, state: "ok", preview: "", encrypted: false, labels: [],
    });
    render(MessageList, {
      title: "Posteingang", subtitle: "", messages: [row(1, true, false), row(2, false, true), row(3, false, false)],
      selectedId: null, readerCollapsed: false, onopen: () => {}, ontogglereader: () => {},
    });
    const zeile = (s: string) => screen.getByText(s).closest("li")!;
    expect(within(zeile("Betreff 1")).getByRole("img", { name: "beantwortet" })).toBeTruthy();
    expect(within(zeile("Betreff 1")).queryByRole("img", { name: "weitergeleitet" })).toBeNull();
    expect(within(zeile("Betreff 2")).getByRole("img", { name: "weitergeleitet" })).toBeTruthy();
    expect(within(zeile("Betreff 3")).queryByTestId("beantwortet")).toBeNull();
    expect(within(zeile("Betreff 3")).queryByTestId("weitergeleitet")).toBeNull();
  });
});
