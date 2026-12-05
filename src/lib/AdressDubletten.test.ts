// Adressvorschläge: schon eingetragene Empfänger werden weder vorgeschlagen
// noch doppelt übernommen.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    suggestAddresses: vi.fn(async () => [
      { name: "Bob Beispiel", email: "bob@example.org" },
      { name: "Bobby Tables", email: "bobby@example.org" },
    ]),
  };
});

import RecipientInput from "./RecipientInput.svelte";
import { applyRecipient, enteredRecipients } from "./format";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Adressvorschläge ohne Dubletten", () => {
  it("erkennt fertige Einträge, auch mit Namen und Komma im Namen", () => {
    const f = '"Müller, Hans" <H@Example.org>, bob@example.org; Carol <carol@example.org>, bo';
    expect([...enteredRecipients(f)].sort()).toEqual(["bob@example.org", "carol@example.org", "h@example.org"]);
    expect(enteredRecipients("bob@example.org").size).toBe(0);
  });

  it("übernimmt eine schon vorhandene Adresse nicht noch einmal", () => {
    expect(applyRecipient("Bob Beispiel <bob@example.org>, bo", { name: "Bob Beispiel", email: "BOB@example.org" })).toBe(
      "Bob Beispiel <bob@example.org>, ",
    );
  });

  it("schlägt eingetragene Adressen nicht vor", async () => {
    render(RecipientInput, { label: "An" });
    const input = screen.getByRole("combobox", { name: "An" });
    await fireEvent.input(input, { target: { value: "Bob Beispiel <bob@example.org>, bo" } });
    const list = await screen.findByRole("listbox", { name: "Vorschläge für An" });
    const opts = [...list.querySelectorAll("[role=option]")].map((o) => o.textContent);
    expect(opts).toHaveLength(1);
    expect(opts[0]).toContain("bobby@example.org");
  });

  it("nichts übrig: keine Liste", async () => {
    render(RecipientInput, { label: "An" });
    const input = screen.getByRole("combobox", { name: "An" });
    await fireEvent.input(input, { target: { value: "bob@example.org, bobby@example.org, bo" } });
    await new Promise((r) => setTimeout(r, 250));
    expect(screen.queryByRole("listbox")).toBeNull();
  });
});
