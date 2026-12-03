// Schreibfenster: Ohne gültige Schlüssel aller Empfänger wird nicht
// verschlüsselt gesendet; eine Antwort auf eine verschlüsselte Nachricht
// lässt sich nicht unverschlüsselt senden.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { KeyCheck } from "./api";

let antwort: KeyCheck;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    checkRecipients: vi.fn(async () => antwort),
    sendMessage: vi.fn(async () => 1),
  };
});

import * as api from "./api";
import Compose from "./Compose.svelte";
import { emptyDraft } from "./format";

const fpr = "0123456789ABCDEF0123456789ABCDEF01234567";

beforeEach(() => {
  vi.mocked(api.sendMessage).mockClear();
});
afterEach(cleanup);

function oeffnen(draft = { ...emptyDraft(), to: "bob@example.org, fremd@example.org", subject: "Hallo" }) {
  return render(Compose, { accountId: "a", initial: draft, onDone: () => {}, onCancel: () => {} });
}

const senden = () => screen.getByRole("button", { name: /senden/i }) as HTMLButtonElement;

describe("Compose", () => {
  it("fehlender Schlüssel sperrt, bis Verschlüsselung ausdrücklich abgeschaltet ist", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [
        { email: "bob@example.org", fingerprint: fpr, problem: null },
        { email: "fremd@example.org", fingerprint: null, problem: "missing" },
      ],
    };
    oeffnen();
    await screen.findByTestId("gesperrt");
    expect(screen.getByText("kein Schlüssel")).toBeTruthy();
    expect(senden().disabled).toBe(true);
    await fireEvent.submit(senden().closest("form")!);
    expect(api.sendMessage).not.toHaveBeenCalled();

    const box = screen.getByTestId("verschluesseln") as HTMLInputElement;
    expect(box.checked).toBe(true);
    await fireEvent.click(box);
    await screen.findByTestId("unverschluesselt");
    expect(senden().disabled).toBe(false);
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: false, sign: true });
  });

  it("widerrufener Schlüssel wird benannt und sperrt", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: null, problem: "revoked" }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    await screen.findByText("Schlüssel widerrufen");
    expect(senden().disabled).toBe(true);
  });

  it("Antwort auf verschlüsselte Nachricht: Verschlüsselung lässt sich nicht abschalten", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "fremd@example.org", fingerprint: null, problem: "missing" }],
    };
    oeffnen({ ...emptyDraft(), to: "fremd@example.org", replyTo: 9, encrypted: true });
    await screen.findByTestId("gesperrt");
    expect(screen.getByTestId("schutzpflicht")).toBeTruthy();
    const box = screen.getByTestId("verschluesseln") as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(true);
    expect(senden().disabled).toBe(true);
    expect(screen.queryByText(/ausdrücklich abschalten/)).toBeNull();
    await fireEvent.submit(senden().closest("form")!);
    expect(api.sendMessage).not.toHaveBeenCalled();
  });

  it("alle Schlüssel gültig: verschlüsselt und signiert, Bezug als lokale Nachricht", async () => {
    antwort = {
      canEncrypt: true,
      canSign: true,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org", replyTo: 9, encrypted: true });
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect(senden().textContent).toContain("Verschlüsselt senden");
    await fireEvent.click(senden());
    await waitFor(() => expect(api.sendMessage).toHaveBeenCalled());
    expect(vi.mocked(api.sendMessage).mock.calls[0]![1]).toMatchObject({ encrypt: true, sign: true, replyTo: 9 });
  });

  it("ohne eigenen Schlüssel: unverschlüsselt mit Hinweis", async () => {
    antwort = {
      canEncrypt: false,
      canSign: false,
      recipients: [{ email: "bob@example.org", fingerprint: fpr, problem: null }],
    };
    oeffnen({ ...emptyDraft(), to: "bob@example.org" });
    await screen.findByText(/kein gültiger eigener Schlüssel/);
    expect((screen.getByTestId("verschluesseln") as HTMLInputElement).disabled).toBe(true);
    await waitFor(() => expect(senden().disabled).toBe(false));
    expect(screen.getByTestId("unverschluesselt")).toBeTruthy();
  });
});
