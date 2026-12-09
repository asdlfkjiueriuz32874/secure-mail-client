// #152 (Feature 41/42): Absender „Von“ aus allen Konten und Aliasen,
// Vorauswahl, Versand über das gewählte Konto und Alias-Verwaltung.
// Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Alias, Senders } from "./api";

let liste: Senders;
let aliase: Alias[];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    sendersList: vi.fn(async () => liste),
    checkRecipients: vi.fn(async () => ({ canEncrypt: false, canSign: false, recipients: [] })),
    sendMessage: vi.fn(async () => 1),
    saveDraft: vi.fn(async (_a: string, id: number | null) => id ?? 77),
    deleteDraft: vi.fn(async () => {}),
    aliasesList: vi.fn(async () => aliase),
    aliasSave: vi.fn(async (accountId: string, id: number | null, email: string, name: string | null) => ({
      id: id ?? 9,
      accountId,
      email,
      name,
      managed: false,
    })),
    aliasDelete: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import AccountAliases from "./AccountAliases.svelte";
import Compose from "./Compose.svelte";
import { emptyDraft, hasAddress, pickSender, replyDraft } from "./format";

const S = (accountId: string, accountName: string, email: string, alias = false, name = accountName) => ({
  accountId,
  accountName,
  email,
  name,
  alias,
});
const senders = [
  S("a", "Alice", "alice@example.org"),
  S("a", "Alice", "info@example.org", true, "Info"),
  S("b", "Firma", "bert@example.com"),
  S("b", "Firma", "support@example.com", true),
];

beforeEach(() => {
  liste = { senders, last: null };
  aliase = [];
  vi.mocked(api.sendMessage).mockClear();
  vi.mocked(api.checkRecipients).mockClear();
  vi.mocked(api.aliasSave).mockClear();
  vi.mocked(api.aliasDelete).mockClear();
});
afterEach(cleanup);

describe("Vorauswahl (format)", () => {
  it("findet ganze Adressen, ohne Groß-/Kleinschreibung", () => {
    expect(hasAddress("Info <INFO@example.org>, x@example.net", "info@example.org")).toBe(true);
    expect(hasAddress("noinfo@example.org", "info@example.org")).toBe(false);
    expect(hasAddress("info@example.org.evil.test", "info@example.org")).toBe(false);
    expect(hasAddress("", "info@example.org")).toBe(false);
  });

  it("Antwort: eigene Adresse aus An/Cc, Konto der Nachricht zuerst", () => {
    const r = pickSender(senders, { account: "b", hints: "support@example.com, alice@example.org", isNew: false });
    expect(r?.email).toBe("support@example.com");
    // Adresse eines anderen Kontos.
    expect(pickSender(senders, { account: "b", hints: "Info <info@example.org>", isNew: false })?.email).toBe(
      "info@example.org",
    );
    // Kein Treffer: Hauptadresse des Kontos.
    expect(pickSender(senders, { account: "b", hints: "fremd@example.net", isNew: false })?.email).toBe(
      "bert@example.com",
    );
  });

  it("neue Nachricht: zuletzt genutzt, sonst Konto der Ansicht", () => {
    const last = { accountId: "b", email: "SUPPORT@example.com" };
    expect(pickSender(senders, { account: "a", last, isNew: true })?.email).toBe("support@example.com");
    // Nicht mehr vorhanden (Alias gelöscht): Konto der Ansicht.
    expect(pickSender(senders, { account: "a", last: { accountId: "b", email: "weg@example.com" }, isNew: true })?.email).toBe(
      "alice@example.org",
    );
    // Antwort ohne Treffer nutzt den letzten Absender nicht.
    expect(pickSender(senders, { account: "a", last, isNew: false })?.email).toBe("alice@example.org");
    expect(pickSender([], { account: "a", isNew: true })).toBeNull();
  });

  it("Allen antworten: alle eigenen Adressen fallen heraus", () => {
    const d = replyDraft(
      {
        replyTo: ["carla@example.net"],
        others: ["info@example.org", "dora@example.net", "bert@example.com"],
        subject: "Re: x",
        quote: "> x",
        encrypted: false,
      },
      5,
      ["alice@example.org", "info@example.org", "bert@example.com"],
      true,
      "Carla schrieb:",
    );
    expect(d.to).toBe("carla@example.net");
    expect(d.cc).toBe("dora@example.net");
  });
});

describe("Feld „Von“", () => {
  it("listet alle Absender nach Konto gruppiert und sendet über das gewählte Konto", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "carla@example.net", subject: "Hallo" },
      onDone: () => {},
      onCancel: () => {},
    });
    const von = (await screen.findByTestId("feld-von")) as HTMLSelectElement;
    const gruppen = [...von.querySelectorAll("optgroup")];
    expect(gruppen.map((g) => g.label)).toEqual(["Alice", "Firma"]);
    expect([...gruppen[1]!.querySelectorAll("option")].map((o) => o.textContent)).toEqual([
      "Firma <bert@example.com>",
      "Firma <support@example.com> (Alias)",
    ]);
    // Neue Nachricht ohne letzten Absender: Konto der Ansicht.
    expect(von.selectedOptions[0]!.textContent).toBe("Alice <alice@example.org>");
    expect(screen.queryByTestId("von-hinweis")).toBeNull();

    von.value = [...von.options].find((o) => o.textContent?.startsWith("Firma <support"))!.value;
    await fireEvent.change(von);
    expect((await screen.findByTestId("von-hinweis")).textContent).toContain("Firma");
    // Schlüsselstatus vom sendenden Konto.
    await waitFor(() => expect(api.checkRecipients).toHaveBeenLastCalledWith("b", ["carla@example.net"]));
    const senden = screen.getByTestId("senden") as HTMLButtonElement;
    await waitFor(() => expect(senden.disabled).toBe(false));
    await fireEvent.click(senden);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    // Entwurf bleibt im Konto des Schreibfensters, gesendet über „b“.
    const [konto, d] = vi.mocked(api.sendMessage).mock.calls[0]!;
    expect(konto).toBe("a");
    expect(d).toMatchObject({ fromAccount: "b", fromEmail: "support@example.com" });
  });

  it("Antwort: Adresse, an die das Original ging, ist vorausgewählt", async () => {
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "carla@example.net", replyTo: 3, fromHints: "Carla <carla@example.net>, info@example.org" },
      onDone: () => {},
      onCancel: () => {},
    });
    const von = (await screen.findByTestId("feld-von")) as HTMLSelectElement;
    await waitFor(() => expect(von.selectedOptions[0]!.textContent).toBe("Info <info@example.org> (Alias)"));
  });

  it("neue Nachricht: zuletzt genutzter Absender", async () => {
    liste = { senders, last: { accountId: "b", email: "bert@example.com" } };
    render(Compose, { accountId: "a", initial: emptyDraft(), onDone: () => {}, onCancel: () => {} });
    const von = (await screen.findByTestId("feld-von")) as HTMLSelectElement;
    await waitFor(() => expect(von.selectedOptions[0]!.textContent).toBe("Firma <bert@example.com>"));
  });

  it("ohne Absenderliste: kein Feld, Versand wie bisher über das Konto", async () => {
    vi.mocked(api.sendersList).mockRejectedValueOnce("Tresor gesperrt");
    render(Compose, {
      accountId: "a",
      initial: { ...emptyDraft(), to: "carla@example.net" },
      onDone: () => {},
      onCancel: () => {},
    });
    const senden = screen.getByTestId("senden") as HTMLButtonElement;
    await waitFor(() => expect(senden.disabled).toBe(false));
    expect(screen.queryByTestId("feld-von")).toBeNull();
    await fireEvent.click(senden);
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ fromAccount: null, fromEmail: null });
  });
});

describe("Aliase in den Kontoeinstellungen", () => {
  it("anlegen, bearbeiten, löschen", async () => {
    aliase = [{ id: 1, accountId: "a", email: "info@example.org", name: "Info", managed: false }];
    render(AccountAliases, { accountId: "a", accountName: "Alice", readonly: false });
    const eintrag = await screen.findByTestId("alias");
    expect(eintrag.textContent).toContain("info@example.org");

    await fireEvent.click(screen.getByTestId("alias-neu"));
    await fireEvent.input(screen.getByTestId("alias-adresse"), { target: { value: "support@example.org" } });
    await fireEvent.input(screen.getByTestId("alias-name"), { target: { value: "  " } });
    await fireEvent.click(screen.getByTestId("alias-speichern"));
    await waitFor(() => expect(api.aliasSave).toHaveBeenCalledWith("a", null, "support@example.org", null));
    await waitFor(() => expect(screen.getAllByTestId("alias")).toHaveLength(2));

    await fireEvent.click(screen.getByRole("button", { name: "Alias info@example.org bearbeiten" }));
    const feld = screen.getByTestId("alias-adresse") as HTMLInputElement;
    expect(feld.value).toBe("info@example.org");
    await fireEvent.input(feld, { target: { value: "kontakt@example.org" } });
    await fireEvent.click(screen.getByTestId("alias-speichern"));
    await waitFor(() => expect(api.aliasSave).toHaveBeenLastCalledWith("a", 1, "kontakt@example.org", "Info"));

    await fireEvent.click(screen.getByRole("button", { name: "Alias kontakt@example.org löschen" }));
    await waitFor(() => expect(api.aliasDelete).toHaveBeenCalledWith("a", 1));
    await waitFor(() => expect(screen.getAllByTestId("alias")).toHaveLength(1));
  });

  it("Fehler des Kerns erscheint, Liste bleibt", async () => {
    vi.mocked(api.aliasSave).mockRejectedValueOnce("Ungültige Eingabe: Diesen Alias gibt es schon");
    render(AccountAliases, { accountId: "a", accountName: "Alice", readonly: false });
    await fireEvent.click(await screen.findByTestId("alias-neu"));
    await fireEvent.input(screen.getByTestId("alias-adresse"), { target: { value: "info@example.org" } });
    await fireEvent.click(screen.getByTestId("alias-speichern"));
    expect((await screen.findByRole("alert")).textContent).toContain("gibt es schon");
    expect(screen.queryAllByTestId("alias")).toHaveLength(0);
  });

  it("vom Relay eingerichtet: nur lesbar", async () => {
    aliase = [{ id: 1, accountId: "a", email: "info@example.org", name: null, managed: true }];
    render(AccountAliases, { accountId: "a", accountName: "Alice", readonly: true });
    const eintrag = await screen.findByTestId("alias");
    expect(within(eintrag).getByText("vom Relay")).toBeTruthy();
    expect(within(eintrag).queryByRole("button")).toBeNull();
    expect(screen.queryByTestId("alias-neu")).toBeNull();
    expect(screen.getByTestId("aliase-relay")).toBeTruthy();
  });

  it("höchstens 20 Aliase", async () => {
    aliase = Array.from({ length: 20 }, (_, i) => ({
      id: i + 1,
      accountId: "a",
      email: `a${i}@example.org`,
      name: null,
      managed: false,
    }));
    render(AccountAliases, { accountId: "a", accountName: "Alice", readonly: false });
    await waitFor(() => expect(screen.getAllByTestId("alias")).toHaveLength(20));
    expect((screen.getByTestId("alias-neu") as HTMLButtonElement).disabled).toBe(true);
  });
});
