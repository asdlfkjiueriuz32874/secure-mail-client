// Labels mit Farbe: Auswahl in den Einstellungen, Punkt in der Liste.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ordner = [{ id: 1, name: "INBOX", delimiter: "/", displayName: "INBOX", specialUse: "inbox", selectable: true, total: 1, unread: 0 }];
const zeile = {
  id: 10, subject: "Angebot", from: "bob@example.org", date: null, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 10, state: "ok", preview: "", encrypted: false, labels: ["Wichtig", "Privat"],
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [{ id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org", imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls", smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls" }]),
    listFolders: vi.fn(async () => ordner),
    listMessages: vi.fn(async () => [zeile]),
    mailSyncInfo: vi.fn(async () => []),
    syncSoon: vi.fn(async () => {}),
    onSync: vi.fn(async () => () => {}),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    uiSelectionGet: vi.fn(async () => ({ accountId: "a", folderId: 1, messageId: null })),
    uiSelectionSet: vi.fn(async () => {}),
    labelsList: vi.fn(async () => [
      { name: "Wichtig", keyword: "Wichtig", color: "red" },
      { name: "Privat", keyword: "Privat" },
    ]),
    labelSetColor: vi.fn(async (keyword: string, color: string | null) => ({ name: keyword, keyword, color })),
  };
});

import * as api from "./api";
import LabelSettings from "./LabelSettings.svelte";
import Mailbox from "./Mailbox.svelte";
import { labelColor } from "./davcolors";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Labelfarben", () => {
  it("nur Palettenwerte werden zur Farbe", () => {
    expect(labelColor({ color: "green" })).toBe("var(--cal-green)");
    expect(labelColor({ color: null })).toBeNull();
    expect(labelColor({ color: "url(x)" })).toBeNull();
    expect(labelColor(undefined)).toBeNull();
  });

  it("Einstellungen: Farbe wählen und entfernen", async () => {
    render(LabelSettings);
    const wichtig = await screen.findByRole("radiogroup", { name: "Farbe für Wichtig" });
    expect((within(wichtig).getByRole("radio", { name: "Rot" }) as HTMLInputElement).checked).toBe(true);
    const privat = screen.getByRole("radiogroup", { name: "Farbe für Privat" });
    expect((within(privat).getByRole("radio", { name: "Keine Farbe" }) as HTMLInputElement).checked).toBe(true);

    await fireEvent.click(within(privat).getByRole("radio", { name: "Blau" }));
    expect(api.labelSetColor).toHaveBeenCalledWith("Privat", "blue");
    await waitFor(() => expect(screen.getAllByTestId("label-farbe")[1]!.getAttribute("style")).toContain("var(--cal-blue)"));

    await fireEvent.click(within(wichtig).getByRole("radio", { name: "Keine Farbe" }));
    expect(api.labelSetColor).toHaveBeenCalledWith("Wichtig", null);
  });

  it("Fehler wird angezeigt, Farbe bleibt", async () => {
    vi.mocked(api.labelSetColor).mockRejectedValueOnce("Ungültige Eingabe: Farbe ist nicht in der Palette");
    render(LabelSettings);
    const privat = await screen.findByRole("radiogroup", { name: "Farbe für Privat" });
    await fireEvent.click(within(privat).getByRole("radio", { name: "Grün" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Palette");
    expect(screen.getAllByTestId("label-farbe")[1]!.getAttribute("style") ?? "").not.toContain("--cal-green");
  });

  it("Liste: farbiger Punkt nur bei Labels mit Farbe", async () => {
    render(Mailbox);
    await screen.findByText("Angebot");
    await waitFor(() => expect(screen.getAllByTestId("label-pille")[0]!.querySelector(".ldot")).toBeTruthy());
    const [w, p] = screen.getAllByTestId("label-pille");
    expect(w!.querySelector(".ldot")!.getAttribute("style")).toContain("var(--cal-red)");
    expect(p!.querySelector(".ldot")).toBeNull();
  });
});
