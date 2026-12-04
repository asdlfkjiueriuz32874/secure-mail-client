// Etappe 14: Adressvorschläge (combobox), Anhänge beim Schreiben, Autostart.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    suggestAddresses: vi.fn(async (q: string) =>
      [
        { name: "Bob Beispiel", email: "bob@example.org" },
        { name: "Carol Bobbel", email: "carol@example.org" },
      ].filter((s) => s.name.toLowerCase().includes(q.toLowerCase()) || s.email.includes(q.toLowerCase())),
    ),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [{ email: "bob@example.org", fingerprint: null, problem: "missing" }] })),
    cryptoPreferencesGet: vi.fn(async () => ({ autoEncrypt: true, searchEncrypted: false, pendingCopies: 0 })),
    pickAttachments: vi.fn(async () => [{ id: 41, name: "plan.pdf", mime: "application/pdf", size: 2048 }]),
    removeAttachment: vi.fn(async () => {}),
    saveDraft: vi.fn(async () => 9),
    sendMessage: vi.fn(async () => 1),
    autostartGet: vi.fn(async () => false),
    autostartSet: vi.fn(async (on: boolean) => on),
    trayAvailable: vi.fn(async () => true),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import RecipientInput from "./RecipientInput.svelte";
import StartSettings from "./StartSettings.svelte";
import { applyRecipient, emptyDraft, lastRecipientToken } from "./format";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Adressvorschläge", () => {
  it("Hilfsfunktionen", () => {
    expect(lastRecipientToken("a@example.org, bo")).toBe("bo");
    expect(applyRecipient("a@example.org, bo", { name: "Bob Beispiel", email: "bob@example.org" })).toBe(
      "a@example.org, Bob Beispiel <bob@example.org>, ",
    );
    expect(applyRecipient("x", { name: "Müller, Hans", email: "h@example.org" })).toBe('"Müller, Hans" <h@example.org>, ');
    expect(applyRecipient("x", { name: 'Bö"se <x>', email: "b@example.org" })).toBe("Böse x <b@example.org>, ");
  });

  it("combobox mit Tastatur", async () => {
    render(RecipientInput, { label: "An", testid: "feld" });
    const input = screen.getByRole("combobox", { name: "An" });
    await fireEvent.input(input, { target: { value: "bo" } });
    const list = await screen.findByRole("listbox", { name: "Vorschläge für An" });
    expect(list.querySelectorAll("[role=option]")).toHaveLength(2);
    expect(input.getAttribute("aria-expanded")).toBe("true");
    await fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toMatch(/opt-1$/);
    await fireEvent.keyDown(input, { key: "ArrowUp" });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect((input as HTMLInputElement).value).toBe("Bob Beispiel <bob@example.org>, ");
    expect(screen.queryByRole("listbox")).toBeNull();
    // Escape schließt ohne Übernahme.
    await fireEvent.input(input, { target: { value: "Bob Beispiel <bob@example.org>, car" } });
    await screen.findByRole("listbox");
    await fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(api.suggestAddresses).toHaveBeenLastCalledWith("car");
  });
});

describe("Anhänge beim Schreiben", () => {
  it("anhängen, entfernen, mit dem Entwurf speichern und senden", async () => {
    render(Compose, { accountId: "a", initial: { ...emptyDraft(), to: "bob@example.org", subject: "Plan" }, onDone: () => {}, onCancel: () => {} });
    await fireEvent.click(screen.getByTestId("datei-anhaengen"));
    expect(await screen.findByText("plan.pdf")).toBeTruthy();
    await waitFor(() => expect(api.saveDraft).toHaveBeenCalled(), { timeout: 3000 });
    expect(vi.mocked(api.saveDraft).mock.calls.at(-1)![5]).toEqual([41]);
    const send = screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    await fireEvent.click(send);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ attachmentIds: [41] });
  });

  it("entfernen und Größengrenze", async () => {
    vi.mocked(api.pickAttachments).mockResolvedValueOnce([{ id: 7, name: "gross.bin", mime: "application/octet-stream", size: 21 * 1024 * 1024 }]);
    render(Compose, { accountId: "a", initial: { ...emptyDraft(), to: "bob@example.org" }, onDone: () => {}, onCancel: () => {} });
    await fireEvent.click(screen.getByTestId("datei-anhaengen"));
    expect((await screen.findByRole("alert")).textContent).toContain("20 MB");
    const send = screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    await fireEvent.click(screen.getByRole("button", { name: "Anhang gross.bin entfernen" }));
    expect(api.removeAttachment).toHaveBeenCalledWith("a", 7);
    expect(screen.queryByText("gross.bin")).toBeNull();
  });
});

describe("Autostart", () => {
  it("Schalter", async () => {
    render(StartSettings);
    const box = (await screen.findByTestId("autostart")) as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.getByText(/startet dann gesperrt und ausgeblendet/)).toBeTruthy();
    await fireEvent.click(box);
    await waitFor(() => expect(api.autostartSet).toHaveBeenCalledWith(true));
  });
});
