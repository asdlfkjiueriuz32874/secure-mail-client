// Einstellungsdialog: Reiter, Erscheinungsbild wählen und speichern, Esc schließt.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => []),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    relayGet: vi.fn(async () => ({ enabled: false, url: "", pin: null, hasToken: false, tokenStored: false })),
    relayStatus: vi.fn(async () => ({ state: "off", error: null, since: 0 })),
  };
});

import * as api from "./api";
import Settings from "./Settings.svelte";
import { prefs } from "./prefs.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  prefs.theme = "system";
});
afterEach(cleanup);

describe("Einstellungen", () => {
  it("neun Reiter, Darstellung mit drei Zuständen, „System“ voreingestellt", async () => {
    render(Settings, { autoLockMinutes: 15 });
    const tabs = screen.getAllByRole("tab").map((t) => t.textContent?.trim());
    expect(tabs).toEqual(["Konten", "Kalender", "Kontakte", "Schlüssel", "Mitteilungen", "Sicherheit", "Relay", "Regeln", "Darstellung"]);
    await fireEvent.click(screen.getByRole("tab", { name: "Darstellung" }));
    const radios = screen.getAllByRole("radio") as HTMLInputElement[];
    expect(radios.map((r) => r.value)).toEqual(["system", "light", "dark"]);
    expect((screen.getByTestId("theme-system") as HTMLInputElement).checked).toBe(true);
  });

  it("Wahl „Dunkel“ gilt sofort und wird gespeichert", async () => {
    render(Settings, { autoLockMinutes: 15 });
    await fireEvent.click(screen.getByRole("tab", { name: "Darstellung" }));
    await fireEvent.click(screen.getByTestId("theme-dark"));
    await waitFor(() =>
      expect(api.uiPreferencesSet).toHaveBeenCalledWith(expect.objectContaining({ theme: "dark" })),
    );
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect((screen.getByTestId("theme-dark") as HTMLInputElement).checked).toBe(true);
  });

  it("Relay hat einen eigenen Reiter, Standard aus, Token maskiert", async () => {
    render(Settings, { autoLockMinutes: 15 });
    await fireEvent.click(screen.getByRole("tab", { name: "Relay" }));
    expect(screen.getByRole("tabpanel").getAttribute("aria-labelledby")).toBe("tab-relay");
    expect(await screen.findByRole("heading", { name: "Relay (WSS-Tunnel)" })).toBeTruthy();
    expect(((await screen.findByTestId("relay-enabled")) as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("relay-token") as HTMLInputElement).type).toBe("password");
    await fireEvent.click(screen.getByRole("tab", { name: "Sicherheit" }));
    expect(screen.queryByRole("heading", { name: "Relay (WSS-Tunnel)" })).toBeNull();
  });

  it("Esc schließt den Dialog", async () => {
    const onclose = vi.fn();
    render(Settings, { autoLockMinutes: 15, onclose });
    await fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onclose).toHaveBeenCalled();
  });
});
