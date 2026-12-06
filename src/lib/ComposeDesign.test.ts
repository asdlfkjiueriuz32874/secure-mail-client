// Verfassen, Variante B (Issue #81): Empfänger-Chips, Cc/Bcc-Umschalter,
// Senden im Kopf, Schloss am Betreff, Dropzone unten. Nur synthetische
// Adressen (example.org).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async (_a: string, list: string[]) => ({
      canEncrypt: true,
      canSign: true,
      recipients: list.map((email) => ({ email, fingerprint: null, problem: "missing" })),
    })),
    sendMessage: vi.fn(async () => 1),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    deleteDraft: vi.fn(async () => {}),
    suggestAddresses: vi.fn(async () => [{ name: "Bob Beispiel", email: "bob@example.org" }]),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import RecipientInput from "./RecipientInput.svelte";
import { emptyDraft, recipientChip, recipientParts } from "./format";

beforeEach(() => {
  vi.mocked(api.sendMessage).mockClear();
});
afterEach(cleanup);

const chips = () => [...document.querySelectorAll(".chip span")].map((e) => e.textContent);

describe("Empfängerzeile zerlegen", () => {
  it("Trenner in Anführungszeichen und spitzen Klammern zählen nicht", () => {
    expect(recipientParts('"Müller, Hans" <h@example.org>; a@example.org, an')).toEqual({
      done: ['"Müller, Hans" <h@example.org>', "a@example.org"],
      rest: "an",
    });
    expect(recipientParts("a@example.org, ")).toEqual({ done: ["a@example.org"], rest: "" });
    expect(recipientParts("")).toEqual({ done: [], rest: "" });
  });
  it("Chip zeigt den Namen, ungültige Einträge sind erkennbar", () => {
    expect(recipientChip('"Müller, Hans" <h@example.org>')).toEqual({ label: "Müller, Hans", address: "h@example.org", valid: true });
    expect(recipientChip("bob@example.org")).toEqual({ label: "bob@example.org", address: "bob@example.org", valid: true });
    expect(recipientChip("kein Name").valid).toBe(false);
  });
});

describe("Empfänger-Chips", () => {
  it("Komma macht einen Chip, Eingabe übernimmt, Rücktaste und Entfernen-Knopf löschen", async () => {
    const r = render(RecipientInput, { label: "An", chips: true });
    const input = screen.getByRole("combobox", { name: "An" }) as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "a@example.org, b@exa" } });
    expect(chips()).toEqual(["a@example.org"]);
    expect(input.value).toBe("b@exa");
    await fireEvent.input(input, { target: { value: "b@example.org" } });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect(chips()).toEqual(["a@example.org", "b@example.org"]);
    expect(input.value).toBe("");
    // Rücktaste im leeren Feld entfernt den letzten Chip.
    await fireEvent.keyDown(input, { key: "Backspace" });
    expect(chips()).toEqual(["a@example.org"]);
    await fireEvent.click(screen.getByRole("button", { name: "Empfänger a@example.org entfernen" }));
    expect(chips()).toEqual([]);
    r.unmount();
  });

  it("Vorschlag wird zum Chip mit Namen; ungültiger Eintrag ist markiert", async () => {
    render(RecipientInput, { label: "An", chips: true });
    const input = screen.getByRole("combobox", { name: "An" }) as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "bo" } });
    await screen.findByRole("listbox", { name: "Vorschläge für An" });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect(chips()).toEqual(["Bob Beispiel"]);
    expect(input.value).toBe("");
    await fireEvent.input(input, { target: { value: "kein-at, " } });
    expect(document.querySelector(".chip.invalid")?.textContent).toContain("kein-at");
  });

  it("Verlassen des Feldes übernimmt den angefangenen Eintrag", async () => {
    render(RecipientInput, { label: "An", chips: true });
    const input = screen.getByRole("combobox", { name: "An" }) as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "c@example.org" } });
    await fireEvent.blur(input);
    await waitFor(() => expect(chips()).toEqual(["c@example.org"]));
  });
});

describe("Verfassen, Variante B", () => {
  it("Senden im Kopf, Schloss am Betreff, Dropzone am Ende, Cc/Bcc auf Wunsch", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org, carl@example.org", subject: "Plan" },
      onDone: () => {},
      onCancel: () => {},
    });
    const form = document.querySelector("form.compose")!;
    // Senden steht im Kopf neben dem Titel.
    expect(form.querySelector(".headrow [data-testid=senden]")).toBeTruthy();
    // Schloss in der Betreff-Zeile.
    expect(form.querySelector(".subjectrow [data-testid=schloss-status]")).toBeTruthy();
    // Dropzone ist das letzte Bedienelement des Formulars.
    const buttons = [...form.querySelectorAll("button")];
    expect(buttons.at(-1)?.getAttribute("data-testid")).toBe("datei-anhaengen");
    // Empfänger als Chips.
    expect(chips()).toEqual(["bob@example.org", "carl@example.org"]);
    // Cc/Bcc erst nach Umschalten.
    expect(screen.queryByRole("combobox", { name: "Cc" })).toBeNull();
    const toggle = screen.getByTestId("cc-bcc");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("combobox", { name: "Cc" })).toBeTruthy();
    expect(screen.getByRole("combobox", { name: "Bcc" })).toBeTruthy();
  });

  it("Chip entfernen ändert die Empfänger beim Senden", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org, carl@example.org", subject: "Plan" },
      onDone: () => {},
      onCancel: () => {},
    });
    await fireEvent.click(screen.getByRole("button", { name: "Empfänger carl@example.org entfernen" }));
    const send = screen.getByTestId("senden") as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    await fireEvent.click(send);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(JSON.stringify(vi.mocked(api.sendMessage).mock.calls[0])).not.toContain("carl@example.org");
  });

  it("vorhandenes Cc öffnet die Zeilen sofort", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "bob@example.org", cc: "dora@example.org" },
      onDone: () => {},
      onCancel: () => {},
    });
    expect(screen.getByRole("combobox", { name: "Cc" })).toBeTruthy();
    expect(screen.getByTestId("cc-bcc").getAttribute("aria-expanded")).toBe("true");
  });

  it("ohne Beschriftung „Text“ über dem Textbereich; „Nur Text“ steht darunter (Issue #89)", async () => {
    render(Compose, { accountId: "a", initial: { ...emptyDraft(), to: "bob@example.org" }, onDone: () => {}, onCancel: () => {} });
    const form = document.querySelector("form.compose")!;
    expect([...form.querySelectorAll(".lbl, span")].some((e) => e.textContent?.trim() === "Text")).toBe(false);
    const editor = screen.getByTestId("html-editor");
    const zeile = screen.getByTestId("nur-text-zeile");
    // Die Checkbox folgt im Dokument nach dem Editor.
    expect(editor.compareDocumentPosition(zeile) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await fireEvent.click(screen.getByTestId("nur-text"));
    const text = screen.getByLabelText("Text");
    expect(text.compareDocumentPosition(zeile) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
