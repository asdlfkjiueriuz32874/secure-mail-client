// Version im Fuß der Einstellungen (Release: 0.0.<Laufnummer>, run_id, Commit).
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => []),
    appInfo: vi.fn(async () => ({ version: "0.0.17", runId: "47340462151", commit: "b530c83abcde" })),
  };
});

import * as api from "./api";
import Settings from "./Settings.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Version im Einstellungsfuß", () => {
  it("zeigt Version, Build-Nummer (run_id) und Commit", async () => {
    render(Settings, { autoLockMinutes: 15 });
    const v = await screen.findByTestId("version");
    expect(v.textContent).toBe("Version 0.0.17 · Build 47340462151 · b530c83abcde");
    expect(screen.getByTestId("einstellungen-fuss").textContent).toContain("Secure Mailclient");
  });

  it("Entwicklungsbuild", async () => {
    vi.mocked(api.appInfo).mockResolvedValueOnce({ version: "0.0.0", runId: null, commit: null });
    render(Settings, { autoLockMinutes: 15 });
    expect((await screen.findByTestId("version")).textContent).toBe("Entwicklungsversion");
  });

  it("Fehler beim Abfragen: Fuß ohne Version, Dialog bleibt nutzbar", async () => {
    vi.mocked(api.appInfo).mockRejectedValueOnce("Interner Fehler.");
    render(Settings, { autoLockMinutes: 15 });
    await Promise.resolve();
    expect(screen.queryByTestId("version")).toBeNull();
    expect(screen.getAllByRole("tab").length).toBe(8);
  });
});
