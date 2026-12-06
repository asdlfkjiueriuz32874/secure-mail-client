// Betreff verschlüsseln je Konto: Standard aus, Umschalten speichert, Fehler sichtbar.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const konto = {
  id: "a", name: "Alice", email: "alice@example.org", username: "alice@example.org",
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
};

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => [konto]),
    mailSyncInfo: vi.fn(async () => [{ accountId: "a", syncMinutes: 1, lastSync: null }]),
    accountSignatureGet: vi.fn(async () => ""),
    accountProtectSubjectGet: vi.fn(async () => false),
    accountProtectSubjectSet: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Accounts from "./Accounts.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Betreff verschlüsseln", () => {
  it("ist standardmäßig aus und speichert beim Umschalten", async () => {
    render(Accounts);
    const box = (await screen.findByLabelText("Betreff verschlüsseln")) as HTMLInputElement;
    await waitFor(() => expect(api.accountProtectSubjectGet).toHaveBeenCalledWith("a"));
    expect(box.checked).toBe(false);
    expect(box.getAttribute("aria-describedby")).toBe("betreff-hinweis-a");
    await fireEvent.click(box);
    await waitFor(() => expect(api.accountProtectSubjectSet).toHaveBeenCalledWith("a", true));
    expect(box.checked).toBe(true);
  });

  it("Fehler vom Kern erscheint, Zustand bleibt", async () => {
    vi.mocked(api.accountProtectSubjectSet).mockRejectedValueOnce("Konto nicht gefunden.");
    render(Accounts);
    const box = (await screen.findByLabelText("Betreff verschlüsseln")) as HTMLInputElement;
    await waitFor(() => expect(api.accountProtectSubjectGet).toHaveBeenCalled());
    await fireEvent.click(box);
    expect((await screen.findByRole("alert")).textContent).toContain("Konto nicht gefunden");
    expect(box.checked).toBe(false);
  });
});
