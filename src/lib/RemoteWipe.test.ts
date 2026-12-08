// Remote-Wipe (Feature 40, #139): Hinweis nach „managed“, Rückkehr zur
// Einrichtung nach „all“, Protokoll in den Relay-Einstellungen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WipeEvent, WipeRecord } from "./api";

let wipeCb: ((e: WipeEvent) => void) | null = null;
let initialized = true;
let protokoll: WipeRecord[] = [];

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized, unlocked: initialized, autoLockMinutes: 15 })),
    onLocked: vi.fn(async () => () => {}),
    onRelayWipe: vi.fn(async (cb: (e: WipeEvent) => void) => {
      wipeCb = cb;
      return () => {};
    }),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    listAccounts: vi.fn(async () => []),
    listFolders: vi.fn(async () => []),
    listMessages: vi.fn(async () => []),
    mailSyncInfo: vi.fn(async () => []),
    onSync: vi.fn(async () => () => {}),
    uiSelectionGet: vi.fn(async () => null),
    mailtoTake: vi.fn(async () => null),
    onMailto: vi.fn(async () => () => {}),
    relayGet: vi.fn(async () => ({ enabled: true, url: "wss://relay.example.org/v1/tunnel", pin: null, hasToken: true, tokenStored: true })),
    relayStatus: vi.fn(async () => ({ state: "connected", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    relayWipeLog: vi.fn(async () => protokoll),
  };
});

import * as api from "./api";
import App from "../App.svelte";
import WipeNotice from "./WipeNotice.svelte";
import RelaySettings from "./RelaySettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  wipeCb = null;
  initialized = true;
  protokoll = [];
});
afterEach(cleanup);

describe("Remote-Wipe", () => {
  it("Hinweis nennt die Anzahlen, Fokus auf „Verstanden“, Esc schließt", async () => {
    const onclose = vi.fn();
    render(WipeNotice, { wipe: { scope: "managed", accounts: 2, dav: 1, failed: 0 }, onclose });
    const box = screen.getByTestId("wipe-hinweis");
    expect(box.getAttribute("role")).toBe("alertdialog");
    expect(box.textContent).toContain("2 Mailkonten");
    expect(box.textContent).toContain("1 Konto für Kalender und Kontakte");
    expect(screen.queryByTestId("wipe-fehler")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("wipe-ok")));
    await fireEvent.keyDown(box, { key: "Escape" });
    expect(onclose).toHaveBeenCalledTimes(1);
  });

  it("Hinweis nennt fehlgeschlagene Konten", () => {
    render(WipeNotice, { wipe: { scope: "managed", accounts: 1, dav: 0, failed: 1 }, onclose: () => {} });
    expect(screen.getByTestId("wipe-fehler").textContent).toContain("1 Konto konnte nicht entfernt werden");
  });

  it("„managed“: App zeigt den Hinweis und bleibt entsperrt", async () => {
    render(App);
    await waitFor(() => expect(wipeCb).not.toBeNull());
    wipeCb!({ scope: "managed", accounts: 1, dav: 1, failed: 0 });
    expect(await screen.findByTestId("wipe-hinweis")).toBeTruthy();
    await fireEvent.click(screen.getByTestId("wipe-ok"));
    expect(screen.queryByTestId("wipe-hinweis")).toBeNull();
    expect(screen.queryByText("Tresor einrichten")).toBeNull();
  });

  it("„all“: zurück zur Einrichtung mit Hinweis, kein Dialog", async () => {
    render(App);
    await waitFor(() => expect(wipeCb).not.toBeNull());
    initialized = false;
    wipeCb!({ scope: "all", accounts: 2, dav: 1, failed: 0 });
    expect(await screen.findByText("Tresor einrichten")).toBeTruthy();
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Remote-Wipe"));
    expect(screen.queryByTestId("wipe-hinweis")).toBeNull();
  });

  it("Relay-Einstellungen: Protokoll leer bzw. mit Einträgen", async () => {
    const r = render(RelaySettings);
    expect(await screen.findByTestId("relay-wipe-leer")).toBeTruthy();
    r.unmount();
    protokoll = [
      { at: 1_800_000_000, scope: "managed", accounts: 2, dav: 1, failed: 1 },
      { at: 1_790_000_000, scope: "all", accounts: 3, dav: 0, failed: 0 },
    ];
    render(RelaySettings);
    const liste = await screen.findByTestId("relay-wipe-protokoll");
    const eintraege = liste.querySelectorAll("li");
    expect(eintraege.length).toBe(2);
    expect(eintraege[0]!.textContent).toContain("bereitgestellte Konten gelöscht");
    expect(eintraege[0]!.textContent).toContain("1 fehlgeschlagen");
    expect(eintraege[1]!.textContent).toContain("alles gelöscht");
    expect(api.relayWipeLog).toHaveBeenCalled();
  });
});
