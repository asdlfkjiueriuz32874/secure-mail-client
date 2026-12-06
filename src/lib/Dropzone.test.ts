// Anhänge per Dropzone: Ablegen (vom Kern gemeldet), Klick, Duplikate, Fehler,
// Hervorhebung beim Ziehen, An- und Abmelden des Verfassen-Fensters.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Dropped = { accountId: string; attachments: { id: number; name: string; mime: string; size: number }[]; errors: string[] };
const h = vi.hoisted(() => ({
  dropped: null as null | ((e: Dropped) => void),
  drag: null as null | ((over: boolean) => void),
}));

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    suggestAddresses: vi.fn(async () => []),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [] })),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    pickAttachments: vi.fn(async () => [{ id: 1, name: "plan.pdf", mime: "application/pdf", size: 2048 }]),
    removeAttachment: vi.fn(async () => {}),
    saveDraft: vi.fn(async () => 9),
    setComposeDrop: vi.fn(async () => {}),
    onAttachmentsDropped: vi.fn(async (cb: (e: Dropped) => void) => {
      h.dropped = cb;
      return () => (h.dropped = null);
    }),
    onFileDrag: vi.fn(async (cb: (over: boolean) => void) => {
      h.drag = cb;
      return () => (h.drag = null);
    }),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import { emptyDraft } from "./format";

const props = () => ({ accountId: "a", initial: { ...emptyDraft(), to: "bob@example.org" }, onDone: () => {}, onCancel: () => {} });

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Dropzone", () => {
  it("meldet das Verfassen-Fenster an und beim Schließen ab", async () => {
    const r = render(Compose, props());
    await waitFor(() => expect(api.setComposeDrop).toHaveBeenCalledWith("a"));
    r.unmount();
    expect(api.setComposeDrop).toHaveBeenLastCalledWith(null);
  });

  it("abgelegte Dateien erscheinen mit Name und Größe; Fehler und Duplikate werden gemeldet", async () => {
    render(Compose, props());
    await waitFor(() => expect(h.dropped).not.toBeNull());
    h.dropped!({
      accountId: "a",
      attachments: [
        { id: 2, name: "bericht.pdf", mime: "application/pdf", size: 3000 },
        { id: 3, name: "foto.jpg", mime: "image/jpeg", size: 5000 },
      ],
      errors: ["leer.txt: Leere Datei wird nicht angehängt."],
    });
    expect(await screen.findByText("bericht.pdf")).toBeTruthy();
    expect(screen.getByText("foto.jpg")).toBeTruthy();
    expect(screen.getByTestId("anhang-hinweis").textContent).toContain("leer.txt: Leere Datei");
    // Dieselbe Datei nochmals: wird entfernt und gemeldet.
    h.dropped!({ accountId: "a", attachments: [{ id: 4, name: "bericht.pdf", mime: "application/pdf", size: 3000 }], errors: [] });
    await waitFor(() => expect(api.removeAttachment).toHaveBeenCalledWith("a", 4));
    expect(screen.getByTestId("anhang-hinweis").textContent).toContain("bericht.pdf: ist bereits angehängt.");
    expect(screen.getAllByText("bericht.pdf")).toHaveLength(1);
    // Ereignis eines anderen Kontos wird ignoriert.
    h.dropped!({ accountId: "b", attachments: [{ id: 5, name: "fremd.pdf", mime: "application/pdf", size: 1 }], errors: [] });
    await Promise.resolve();
    expect(screen.queryByText("fremd.pdf")).toBeNull();
  });

  it("Klick öffnet die Auswahl; Duplikat aus der Auswahl wird entfernt", async () => {
    render(Compose, props());
    const zone = screen.getByTestId("datei-anhaengen");
    expect(zone.tagName).toBe("BUTTON");
    expect(zone.getAttribute("aria-describedby")).toBe("dropzone-hinweis");
    await fireEvent.click(zone);
    expect(await screen.findByText("plan.pdf")).toBeTruthy();
    vi.mocked(api.pickAttachments).mockResolvedValueOnce([{ id: 6, name: "plan.pdf", mime: "application/pdf", size: 2048 }]);
    await fireEvent.click(zone);
    await waitFor(() => expect(api.removeAttachment).toHaveBeenCalledWith("a", 6));
    expect(screen.getAllByText("plan.pdf")).toHaveLength(1);
  });

  it("hebt die Fläche beim Ziehen hervor", async () => {
    render(Compose, props());
    await waitFor(() => expect(h.drag).not.toBeNull());
    const zone = screen.getByTestId("datei-anhaengen");
    h.drag!(true);
    await waitFor(() => expect(zone.classList.contains("active")).toBe(true));
    expect(zone.textContent).toContain("Loslassen zum Anhängen");
    h.drag!(false);
    await waitFor(() => expect(zone.classList.contains("active")).toBe(false));
  });
});
