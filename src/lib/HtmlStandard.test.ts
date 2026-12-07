// Feature 31 (Änderungsantrag #123): HTML-Fassung standardmäßig anzeigen.
// Standard aus; an: HTML-Ansicht automatisch, ohne fremde Bilder; Text je
// Nachricht wählbar; späte Antwort für eine alte Nachricht wird verworfen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HtmlView, ReadResult } from "./api";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    htmlDefaultGet: vi.fn(async () => false),
    htmlDefaultSet: vi.fn(async (on: boolean) => on),
  };
});

import * as api from "./api";
import MessageView from "./MessageView.svelte";
import HtmlDefaultSettings from "./HtmlDefaultSettings.svelte";
import { htmlDefault } from "./htmlDefault.svelte";

const nachricht = (subject: string, hasHtml = true): ReadResult =>
  ({
    state: "ok",
    view: { subject, from: "bob@example.org", to: "alice@example.org", cc: "", date: null, text: "Text", truncated: false, fromHtml: true, hasHtml, attachments: [] },
    crypto: null,
  }) as unknown as ReadResult;
const ansicht: HtmlView = { url: "smc-html://localhost/t", token: "t", links: [], remoteImages: 2, loadedImages: 0 } as unknown as HtmlView;

beforeEach(() => {
  vi.clearAllMocks();
  htmlDefault.on = false;
});
afterEach(cleanup);

describe("HTML als Standard", () => {
  it("aus (Standard): reiner Text, kein Abruf der HTML-Fassung", async () => {
    const onHtml = vi.fn(async () => ansicht);
    render(MessageView, { result: nachricht("A"), onHtml });
    await Promise.resolve();
    expect(onHtml).not.toHaveBeenCalled();
    expect(screen.getByTestId("ansicht-text").getAttribute("aria-checked")).toBe("true");
  });

  it("an: HTML-Ansicht automatisch, fremde Bilder nicht geladen, Text wählbar", async () => {
    const onHtml = vi.fn(async () => ansicht);
    render(MessageView, { result: nachricht("A"), onHtml, htmlDefault: true });
    await waitFor(() => expect(screen.getByTestId("ansicht-html").getAttribute("aria-checked")).toBe("true"));
    expect(onHtml).toHaveBeenCalledWith(false);
    expect(screen.getByTestId("html-status").textContent).toContain("2 fremde Bilder blockiert");
    await fireEvent.click(screen.getByTestId("ansicht-text"));
    expect(screen.getByTestId("ansicht-text").getAttribute("aria-checked")).toBe("true");
  });

  it("an, aber ohne HTML-Teil: nichts angefordert", async () => {
    const onHtml = vi.fn(async () => ansicht);
    render(MessageView, { result: nachricht("A", false), onHtml, htmlDefault: true });
    await Promise.resolve();
    expect(onHtml).not.toHaveBeenCalled();
  });

  it("späte Antwort für eine vorherige Nachricht wird verworfen", async () => {
    let resolve: (v: HtmlView) => void = () => {};
    const onHtml = vi.fn(() => new Promise<HtmlView>((r) => (resolve = r)));
    const v = render(MessageView, { result: nachricht("A"), onHtml, htmlDefault: true });
    await waitFor(() => expect(onHtml).toHaveBeenCalledTimes(1));
    const first = resolve;
    await v.rerender({ result: nachricht("B", false), onHtml, htmlDefault: true });
    first(ansicht);
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.queryByTestId("html-rahmen")).toBeNull();
    expect(screen.queryByTestId("html-status")).toBeNull();
  });

  it("Einstellung: Standard aus, speichert über den Kern", async () => {
    render(HtmlDefaultSettings);
    const box = (await screen.findByTestId("html-standard")) as HTMLInputElement;
    await waitFor(() => expect(api.htmlDefaultGet).toHaveBeenCalled());
    expect(box.checked).toBe(false);
    await fireEvent.click(box);
    expect(api.htmlDefaultSet).toHaveBeenCalledWith(true);
    await waitFor(() => expect(htmlDefault.on).toBe(true));
  });

  it("Kern nicht erreichbar: bleibt aus", async () => {
    vi.mocked(api.htmlDefaultGet).mockRejectedValueOnce("Tresor gesperrt.");
    htmlDefault.on = true;
    render(HtmlDefaultSettings);
    await waitFor(() => expect(htmlDefault.on).toBe(false));
  });
});
